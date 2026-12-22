package app.library.audiobook

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.ForwardingSimpleBasePlayer
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture

/**
 * What the media session sees: one item as long as the whole book, however many
 * files it is made of. "Next" and "previous" move by chapter.
 */
@OptIn(UnstableApi::class)
class BookPlayer(player: Player, private val controls: Controls) : ForwardingSimpleBasePlayer(player) {
    /** Where the system's buttons end up. */
    interface Controls {
        fun play()
        fun pause()
        fun prepare()
        fun seek(positionMs: Long)
        fun setSpeed(speed: Float)
        fun requestStop()
    }

    class Book(val request: LoadRequest, val timeline: GlobalTimeline, val artwork: ByteArray? = null) {
        val item: MediaItem = MediaItem.Builder().setMediaId("book-${request.bookId}").build()
    }

    /** Call refresh() after setting it, unless the wrapped player is about to change too. */
    var book: Book? = null

    /** Call after something changed that the wrapped player doesn't know about. */
    fun refresh() = invalidateState()

    override fun getState(): State {
        val base = super.getState()
        val state = base.buildUpon().setAvailableCommands(COMMANDS)
        val book = book
        if (book == null || base.timeline.isEmpty) return state.build()

        val timeline = book.timeline
        // Built from the base state's own suppliers, not from the player: they
        // are frozen when playback jumps, which is what lets a listener be told
        // the position before the jump.
        val track = base.currentMediaItemIndex
        val ended = base.playbackState == Player.STATE_ENDED
        fun global(offsetMs: Long) = if (ended) timeline.durationMs else timeline.global(track, offsetMs)

        val chapter = timeline.chapterAt(global(base.contentPositionMsSupplier.get()))
        state
            .setPlaylist(
                ImmutableList.of(
                    MediaItemData.Builder(book.item.mediaId)
                        .setMediaItem(book.item)
                        .setMediaMetadata(metadata(book, chapter))
                        .setTracks(base.currentTracks)
                        .setDurationUs(timeline.durationMs * 1000)
                        .setIsSeekable(true)
                        .build()
                )
            )
            .setCurrentMediaItemIndex(0)
            .setContentPositionMs { global(base.contentPositionMsSupplier.get()) }
            .setContentBufferedPositionMs { global(base.contentBufferedPositionMsSupplier.get()) }
            .setSeekBackIncrementMs(book.request.skipBackMs)
            .setSeekForwardIncrementMs(book.request.skipForwardMs)
        if (base.hasPositionDiscontinuity) {
            // Going from one file to the next is not a jump in the book.
            if (base.positionDiscontinuityReason == Player.DISCONTINUITY_REASON_AUTO_TRANSITION) {
                state.clearPositionDiscontinuity()
            } else {
                state.setPositionDiscontinuity(
                    base.positionDiscontinuityReason,
                    global(base.discontinuityPositionMs)
                )
            }
        }
        return state.build()
    }

    private fun metadata(book: Book, chapter: Int): MediaMetadata {
        val request = book.request
        val chapterTitle = book.timeline.chapters[chapter].title
        // Lock screens and notifications only show the title and the artist,
        // so the chapter has to go in one of those two.
        val byline = listOf(chapterTitle, request.author)
            .filter { it.isNotBlank() && it != request.title }
            .joinToString(" · ")
        return MediaMetadata.Builder()
            .setTitle(request.title)
            .setArtist(byline)
            .setSubtitle(chapterTitle)
            .setAlbumTitle(request.title)
            .setAlbumArtist(request.author)
            .setMediaType(MediaMetadata.MEDIA_TYPE_AUDIO_BOOK)
            .setIsPlayable(true)
            .setIsBrowsable(false)
            .apply {
                book.artwork?.let { setArtworkData(it, MediaMetadata.PICTURE_TYPE_FRONT_COVER) }
            }
            .build()
    }

    override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int): ListenableFuture<*> {
        val timeline = book?.timeline ?: return Futures.immediateVoidFuture()
        when (seekCommand) {
            COMMAND_SEEK_TO_NEXT, COMMAND_SEEK_TO_NEXT_MEDIA_ITEM ->
                timeline.nextChapter(currentPosition)?.let(controls::seek)
            COMMAND_SEEK_TO_PREVIOUS, COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM ->
                controls.seek(timeline.previousChapter(currentPosition))
            COMMAND_SEEK_TO_DEFAULT_POSITION -> controls.seek(0)
            // Skipping back and forward arrives here with the target worked out.
            else -> if (positionMs != C.TIME_UNSET) controls.seek(positionMs)
        }
        return Futures.immediateVoidFuture()
    }

    override fun handleSetPlayWhenReady(playWhenReady: Boolean): ListenableFuture<*> {
        if (playWhenReady) controls.play() else controls.pause()
        return Futures.immediateVoidFuture()
    }

    override fun handlePrepare(): ListenableFuture<*> {
        controls.prepare()
        return Futures.immediateVoidFuture()
    }

    override fun handleSetPlaybackParameters(playbackParameters: PlaybackParameters): ListenableFuture<*> {
        controls.setSpeed(playbackParameters.speed)
        return Futures.immediateVoidFuture()
    }

    override fun handleStop(): ListenableFuture<*> {
        controls.requestStop()
        return Futures.immediateVoidFuture()
    }

    private companion object {
        /** No way to load other media, change the volume or release the player from outside. */
        val COMMANDS: Player.Commands = Player.Commands.Builder()
            .addAll(
                COMMAND_PLAY_PAUSE,
                COMMAND_PREPARE,
                COMMAND_STOP,
                COMMAND_SEEK_TO_DEFAULT_POSITION,
                COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
                COMMAND_SEEK_TO_PREVIOUS,
                COMMAND_SEEK_TO_NEXT,
                COMMAND_SEEK_BACK,
                COMMAND_SEEK_FORWARD,
                COMMAND_SET_SPEED_AND_PITCH,
                COMMAND_GET_CURRENT_MEDIA_ITEM,
                COMMAND_GET_TIMELINE,
                COMMAND_GET_METADATA,
                COMMAND_GET_AUDIO_ATTRIBUTES,
            )
            .build()
    }
}
