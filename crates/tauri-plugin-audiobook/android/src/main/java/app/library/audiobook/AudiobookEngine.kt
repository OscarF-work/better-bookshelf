package app.library.audiobook

import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.FileDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.extractor.DefaultExtractorsFactory
import java.io.File

/**
 * Plays one audiobook at a time: the player, the sleep timer and the saving of
 * positions. Main thread only.
 */
@OptIn(UnstableApi::class)
class AudiobookEngine(
    context: Context,
    private val saved: SavedPositions,
    private val listener: Listener,
) : BookPlayer.Controls {
    interface Listener {
        fun onStateChanged()

        /** The place to go on from later: called whenever a position is saved, and for a new speed. */
        fun onMoved(place: Place)

        /** Stop was pressed somewhere in the system. */
        fun onStopRequested()
    }

    private val main = Handler(Looper.getMainLooper())
    private val exo: ExoPlayer = ExoPlayer.Builder(context)
        // Local files only, and no other kind of stream.
        .setMediaSourceFactory(
            ProgressiveMediaSource.Factory(
                FileDataSource.Factory(),
                // Some MP3 and AAC files carry no index. Without this they can't be seeked at all.
                DefaultExtractorsFactory().setConstantBitrateSeekingEnabled(true),
            )
        )
        .setAudioAttributes(
            AudioAttributes.Builder()
                .setUsage(C.USAGE_MEDIA)
                // Speech is paused under a navigation prompt, where music would only be turned down.
                .setContentType(C.AUDIO_CONTENT_TYPE_SPEECH)
                .build(),
            /* handleAudioFocus= */ true,
        )
        .setHandleAudioBecomingNoisy(true)
        .setWakeMode(C.WAKE_MODE_LOCAL)
        .build()

    val player = BookPlayer(exo, this)

    private val sleep = SleepTimer()
    private var schedule = SaveSchedule(0, 0)
    private var error: String? = null
    private var lastTickMs = 0L
    private var lastReportMs = 0L
    private var lastChapter = 0
    private val tick = Runnable { onTick() }

    init {
        // Added after BookPlayer's own listener, so it is up to date by the
        // time this one reports a change.
        exo.addListener(Events())
    }

    /** The paths in the request must have been checked already. */
    fun load(request: LoadRequest) {
        save()
        val timeline = GlobalTimeline(request.tracks.map { it.durationMs }, request.chapters)
        sleep.off()
        error = null
        exo.volume = 1f
        // Pressing play on a finished book starts it again.
        val atEnd = timeline.clamp(request.positionMs) == timeline.durationMs
        val start = if (atEnd && request.play) 0 else timeline.clamp(request.positionMs)
        schedule = SaveSchedule(start, SystemClock.elapsedRealtime())
        lastChapter = timeline.chapterAt(start)
        // No refresh: the player would be showing the old files under the new book.
        player.book = BookPlayer.Book(request, timeline)
        val at = timeline.locate(start)
        exo.setMediaItems(
            request.tracks.map { MediaItem.fromUri(Uri.fromFile(File(it.path))) },
            at.track,
            at.offsetMs,
        )
        setSpeed(request.speed)
        exo.playWhenReady = request.play
        exo.prepare()
    }

    /** Ignored if another book was loaded while the cover was being read. */
    fun setArtwork(bookId: Long, artwork: ByteArray) {
        val book = player.book ?: return
        if (book.request.bookId != bookId) return
        player.book = BookPlayer.Book(book.request, book.timeline, artwork)
        player.refresh()
    }

    override fun play() {
        if (exo.playbackState == Player.STATE_ENDED) seek(0)
        prepare()
        exo.play()
    }

    override fun pause() = exo.pause()

    /** Also the way back from an error: tries the same place again. */
    override fun prepare() {
        if (exo.playbackState != Player.STATE_IDLE) return
        error = null
        exo.prepare()
    }

    override fun seek(positionMs: Long) {
        val at = (player.book ?: return).timeline.locate(positionMs)
        exo.seekTo(at.track, at.offsetMs)
    }

    /** Sonic, which ExoPlayer uses for this, changes the tempo and keeps the pitch. */
    override fun setSpeed(speed: Float) {
        require(!speed.isNaN()) { "Not a playback speed" }
        exo.setPlaybackSpeed(speed.coerceIn(MIN_SPEED, MAX_SPEED))
        reportPlace()
    }

    override fun requestStop() = listener.onStopRequested()

    fun setSleep(mode: SleepMode, ms: Long?) {
        val timeline = player.book?.timeline ?: return
        accountForPlayback()
        when (mode) {
            SleepMode.OFF -> sleep.off()
            SleepMode.TIME -> sleep.startTime(ms ?: 0)
            SleepMode.CHAPTER -> sleep.startChapter(timeline.chapterEnd(timeline.chapterAt(positionMs())))
        }
        exo.volume = sleep.volume()
        if (exo.isPlaying) scheduleTick()
        listener.onStateChanged()
    }

    fun fail(message: String) {
        exo.pause()
        error = message
        listener.onStateChanged()
    }

    /** True while the user expects sound, also when buffering or held up by a phone call. */
    fun wantsToPlay(): Boolean = exo.playWhenReady &&
        (exo.playbackState == Player.STATE_READY || exo.playbackState == Player.STATE_BUFFERING)

    fun state(): PlayerState {
        val book = player.book ?: return PlayerState.idle(error)
        val position = positionMs()
        val speed = exo.playbackParameters.speed
        return PlayerState(
            bookId = book.request.bookId,
            positionMs = position,
            durationMs = book.timeline.durationMs,
            playing = wantsToPlay() &&
                exo.playbackSuppressionReason == Player.PLAYBACK_SUPPRESSION_REASON_NONE,
            buffering = exo.playbackState == Player.STATE_BUFFERING,
            speed = speed,
            ended = exo.playbackState == Player.STATE_ENDED,
            error = error,
            sleepMode = sleep.mode,
            sleepRemainingMs = sleep.remainingMs(position, speed),
        )
    }

    /** Saves the position and lets go of everything. The engine can't be used again. */
    fun release() {
        save()
        main.removeCallbacks(tick)
        exo.release()
    }

    private fun positionMs(): Long {
        val timeline = player.book?.timeline ?: return 0
        if (exo.playbackState == Player.STATE_ENDED) return timeline.durationMs
        return timeline.global(exo.currentMediaItemIndex, exo.currentPosition)
    }

    private fun save(force: Boolean = true) {
        val book = player.book ?: return
        val position = positionMs()
        if (schedule.due(position, SystemClock.elapsedRealtime(), force)) {
            saved.save(book.request.bookId, position, book.timeline.durationMs)
            reportPlace()
        }
    }

    private fun reportPlace() {
        val book = player.book ?: return
        listener.onMoved(Place(book.request.bookId, positionMs(), exo.playbackParameters.speed))
    }

    private fun accountForPlayback() {
        val now = SystemClock.elapsedRealtime()
        if (exo.isPlaying) sleep.played(now - lastTickMs)
        lastTickMs = now
    }

    private fun onTick() {
        val timeline = player.book?.timeline ?: return
        if (!exo.isPlaying) return
        accountForPlayback()
        val position = positionMs()
        if (sleep.expired(position)) {
            // The pause is queued before the volume, so the reset isn't heard.
            exo.pause()
            endSleep()
            return
        }
        if (sleep.mode == SleepMode.TIME) exo.volume = sleep.volume()

        val chapter = timeline.chapterAt(position)
        val newChapter = chapter != lastChapter
        if (newChapter) {
            lastChapter = chapter
            player.refresh()
        }
        save(force = false)
        if (newChapter || lastTickMs - lastReportMs >= REPORT_MS - TICK_SLACK_MS) report()
        scheduleTick()
    }

    private fun endSleep() {
        sleep.off()
        exo.volume = 1f
    }

    private fun scheduleTick() {
        val timeline = player.book?.timeline ?: return
        val position = positionMs()
        val speed = exo.playbackParameters.speed
        // Also wake up as the chapter turns over, for the lock screen.
        val chapterMs = if (position < timeline.durationMs) {
            SleepTimer.realTime(timeline.chapterEnd(timeline.chapterAt(position)) - position, speed)
        } else {
            REPORT_MS
        }
        val delay = minOf(REPORT_MS, sleep.nextCheckMs(position, speed), chapterMs)
        main.removeCallbacks(tick)
        main.postDelayed(tick, delay.coerceAtLeast(TICK_SLACK_MS))
    }

    private fun report() {
        lastReportMs = SystemClock.elapsedRealtime()
        listener.onStateChanged()
    }

    private inner class Events : Player.Listener {
        override fun onIsPlayingChanged(isPlaying: Boolean) {
            val now = SystemClock.elapsedRealtime()
            // isPlaying is already false here, so accountForPlayback() would skip the last stretch.
            if (!isPlaying) sleep.played(now - lastTickMs)
            lastTickMs = now
            if (isPlaying) {
                scheduleTick()
            } else {
                main.removeCallbacks(tick)
                // A phone too busy to play smoothly may never get as far as a tick.
                save(force = false)
                // Paused by hand just as it ran out. Pressing play again should not stop at once.
                if (sleep.expired(positionMs())) endSleep()
            }
        }

        override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
            if (!playWhenReady) save()
        }

        override fun onPositionDiscontinuity(
            oldPosition: Player.PositionInfo,
            newPosition: Player.PositionInfo,
            reason: Int,
        ) {
            val timeline = player.book?.timeline ?: return
            if (reason != Player.DISCONTINUITY_REASON_SEEK) return
            val position = positionMs()
            lastChapter = timeline.chapterAt(position)
            if (sleep.mode == SleepMode.CHAPTER) sleep.startChapter(timeline.chapterEnd(lastChapter))
            if (exo.isPlaying) scheduleTick()
            save()
        }

        override fun onPlaybackStateChanged(playbackState: Int) {
            if (playbackState != Player.STATE_ENDED) return
            endSleep()
            exo.pause()
            save()
        }

        override fun onPlayerError(cause: PlaybackException) {
            error = describe(cause)
            exo.pause()
        }

        override fun onEvents(player: Player, events: Player.Events) = report()
    }

    private fun describe(cause: PlaybackException): String {
        val tracks = player.book?.request?.tracks.orEmpty()
        val current = exo.currentMediaItemIndex
        // The next file is opened ahead of time, so it can be the one that failed.
        val missing = listOf(current, current + 1).mapNotNull(tracks::getOrNull).firstOrNull { !File(it.path).exists() }
        if (missing != null) return "This audio file is missing: ${File(missing.path).name}"
        val name = tracks.getOrNull(current)?.let { File(it.path).name } ?: "audio file"
        return "This audio file can't be played: $name (${cause.errorCodeName})"
    }

    private companion object {
        const val REPORT_MS = 1_000L
        const val TICK_SLACK_MS = 20L
        const val MIN_SPEED = 0.25f
        const val MAX_SPEED = 4f
    }
}
