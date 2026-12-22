package app.library.audiobook

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.Process
import android.os.RemoteException
import android.util.Log
import android.view.KeyEvent
import androidx.annotation.OptIn
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.CommandButton
import androidx.media3.session.DefaultMediaNotificationProvider
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSession.ConnectionResult
import androidx.media3.session.MediaSession.ConnectionResult.AcceptedResultBuilder
import androidx.media3.session.MediaSession.ControllerInfo
import androidx.media3.session.MediaSessionService
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import java.io.File
import java.util.concurrent.Executors
import org.json.JSONArray
import org.json.JSONObject

/**
 * Plays the book and owns the lock screen and notification controls. Runs in
 * its own process and carries on without the app.
 *
 * The service is not exported, so other apps can neither bind to it nor send it
 * media button intents. Those matter because Media3 carries them out with the
 * rights of its own notification, without asking who sent them. Nothing that
 * should work needs the export:
 * - The app's plugin binds with ACTION_CONTROL from the same uid.
 * - Notification buttons are PendingIntents, which run as this app.
 * - The lock screen, Bluetooth and other media controllers talk to the media
 *   session directly. SessionCallback only lets in the system and apps that may
 *   control media, and they only get the ordinary transport buttons.
 * - With the session gone, the system sends a headset's play button to
 *   ResumeReceiver. The system may reach components that aren't exported.
 *
 * What it costs: an app can't start this service through a Media3
 * SessionToken for it, or browse it. The latter was never offered.
 *
 * When play is pressed after Android has ended the process, the last book is
 * loaded again before Media3 sees a session. Its own hook for this,
 * onPlaybackResumption, is only called for players that let controllers put
 * media in, which BookPlayer doesn't, and by then it is too late to turn the
 * start down.
 */
@OptIn(UnstableApi::class)
class AudiobookService : MediaSessionService(), AudiobookEngine.Listener {
    private val main = Handler(Looper.getMainLooper())
    private val control = Messenger(Handler(Looper.getMainLooper(), ::onControlMessage))
    private val background = Executors.newSingleThreadExecutor()
    private val clients = LinkedHashMap<IBinder, Client>()
    private lateinit var saved: SavedPositions
    private lateinit var files: RequestFiles
    private lateinit var last: LastBook
    private lateinit var preferences: SharedPreferences
    private var engine: AudiobookEngine? = null
    private var session: MediaSession? = null

    /** Started by a play button with no app around, and nothing has been heard yet. */
    private var resuming = false

    /** [lastSent] is the last state it was told. */
    private class Client(val messenger: Messenger, var lastSent: String)

    override fun onCreate() {
        super.onCreate()
        preferences = getSharedPreferences(Protocol.PREFERENCES, Context.MODE_PRIVATE)
        saved = SavedPositions(PreferenceStore(preferences), System::currentTimeMillis)
        files = LastBook.requestFiles(this)
        last = LastBook.of(this)
        // Media3 leaves the notification of a paused book up when it lets the
        // process go. Without a book to resume, its buttons would do nothing.
        if (!last.exists) cancelNotification()
        setListener(object : Listener {
            override fun onForegroundServiceStartNotAllowedException() {
                if (resuming) stopPlayback(forget = false)
                else engine?.fail("Android didn't allow playback to start in the background. Open the app and press play.")
            }
        })
    }

    override fun onBind(intent: Intent?): IBinder? {
        val binder = super.onBind(intent)
        return if (intent?.action == Protocol.ACTION_CONTROL) control.binder else binder
    }

    override fun onGetSession(controllerInfo: ControllerInfo): MediaSession? = session

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (session == null && intent?.action == Intent.ACTION_MEDIA_BUTTON) {
            // Not passed on: this answers the button, and Media3 would take
            // play/pause for a pause once the book is playing.
            super.onStartCommand(null, flags, startId)
            onButtonWithoutBook(intent)
        } else {
            super.onStartCommand(intent, flags, startId)
        }
        // If the process dies, a book only starts again when someone presses play.
        return START_NOT_STICKY
    }

    /** A button of a notification that outlived the process, or of a headset. */
    private fun onButtonWithoutBook(intent: Intent) {
        @Suppress("DEPRECATION")
        val event: KeyEvent? = intent.getParcelableExtra(Intent.EXTRA_KEY_EVENT)
        val key = event?.takeIf { it.action == KeyEvent.ACTION_DOWN }?.keyCode
        // Also what swiping the notification away sends.
        if (key == KeyEvent.KEYCODE_MEDIA_STOP) last.forget()
        val request = if (key in PLAY_KEYS) last.find() else null

        // First of all: Android crashes a service that was started for the
        // foreground and doesn't go there, whatever else goes wrong.
        val allowed = enterForeground(request)
        if (request != null && allowed && resume(request)) return
        @Suppress("DEPRECATION")
        stopForeground(/* removeNotification= */ true)
        if (!last.exists) cancelNotification()
        stopSelf()
    }

    private fun resume(request: LoadRequest): Boolean = try {
        resuming = true
        load(request)
        true
    } catch (e: Exception) {
        Log.w(TAG, "The last book can't be resumed", e)
        resuming = false
        last.forget()
        false
    }

    /**
     * Holds the place until Media3 puts up its own notification. For a book
     * that is about to play it takes the same id, and is replaced. Otherwise it
     * must not touch the one that is there.
     */
    private fun enterForeground(request: LoadRequest?): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return true
        val channel = DefaultMediaNotificationProvider.DEFAULT_CHANNEL_ID
        val name = getString(DefaultMediaNotificationProvider.DEFAULT_CHANNEL_NAME_RESOURCE_ID)
        getSystemService(NotificationManager::class.java)
            .createNotificationChannel(NotificationChannel(channel, name, NotificationManager.IMPORTANCE_LOW))
        val notification = Notification.Builder(this, channel)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(request?.title)
            .setOnlyAlertOnce(true)
            .build()
        val id = if (request != null) {
            DefaultMediaNotificationProvider.DEFAULT_NOTIFICATION_ID
        } else {
            PLACEHOLDER_NOTIFICATION_ID
        }
        return try {
            startForeground(id, notification)
            true
        } catch (e: IllegalStateException) {
            // ForegroundServiceStartNotAllowedException, from Android 12 on.
            Log.w(TAG, "Not allowed to play from the background", e)
            false
        }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        // Not super's version: that one also stops a book that is only waiting for a phone call to end.
        // The book is kept, so a headset can still go on with it.
        if (engine?.wantsToPlay() != true) stopPlayback(forget = false)
    }

    override fun onDestroy() {
        endSession()
        background.shutdown()
        clients.clear()
        super.onDestroy()
    }

    // --- The app's own channel ---

    private fun onControlMessage(message: Message): Boolean {
        // Only this app can bind, as long as the service isn't exported.
        if (message.sendingUid != Process.myUid()) return true
        val client = message.replyTo ?: return true
        val reply = try {
            Protocol.message(Protocol.REPLY, message.arg1, handle(message, client).toString())
        } catch (e: Exception) {
            Log.w(TAG, "Request ${message.what} failed", e)
            Protocol.message(Protocol.FAILURE, message.arg1, e.message ?: e.toString())
        }
        send(client, reply)
        return true
    }

    private fun handle(message: Message, client: Messenger): JSONObject {
        val args = Protocol.json(message)
        // With no book loaded these do nothing, and the page sees that from the null bookId.
        when (message.what) {
            Protocol.REGISTER -> clients[client.binder] = Client(client, state().toJson().toString())
            Protocol.UNREGISTER -> clients.remove(client.binder)
            Protocol.LOAD -> loadFile(args.getString(Protocol.FILE))
            Protocol.PLAY -> engine?.play()
            Protocol.PAUSE -> engine?.pause()
            Protocol.STOP -> stopPlayback(forget = true)
            Protocol.SEEK -> engine?.seek(args.getLong("positionMs"))
            Protocol.SET_SPEED -> engine?.setSpeed(args.getDouble("speed").toFloat())
            Protocol.SET_SLEEP -> engine?.setSleep(
                SleepMode.of(args.getString("mode")),
                if (args.isNull("ms")) null else args.getLong("ms"),
            )
            Protocol.GET_STATE -> Unit
            Protocol.SAVED_POSITIONS -> return savedPositions()
            Protocol.CLEAR_SAVED -> saved.clear(args.getLong("bookId"), args.getLong("at"))
            else -> throw IllegalArgumentException("Unknown request ${message.what}")
        }
        return state().toJson()
    }

    private fun state(): PlayerState = engine?.state() ?: PlayerState.idle()

    private fun savedPositions() = JSONObject().put(
        "positions",
        JSONArray().apply {
            for (position in saved.all()) {
                put(
                    JSONObject()
                        .put("bookId", position.bookId)
                        .put("positionMs", position.positionMs)
                        .put("durationMs", position.durationMs)
                        .put("at", position.at)
                )
            }
        },
    )

    private fun send(client: Messenger, message: Message) {
        try {
            client.send(message)
        } catch (_: RemoteException) {
            clients.remove(client.binder)
        }
    }

    override fun onStateChanged() {
        if (resuming) checkResumed()
        if (clients.isEmpty()) return
        val body = state().toJson().toString()
        // The player also reports things the page never sees, such as loading ahead.
        for (client in clients.values.toList()) {
            if (client.lastSent == body) continue
            client.lastSent = body
            send(client.messenger, Protocol.message(Protocol.STATE, 0, body))
        }
    }

    /** With no app to show an error in, a book that won't play is let go. */
    private fun checkResumed() {
        val state = state()
        if (state.error != null) {
            resuming = false
            main.post { stopPlayback(forget = true) }
        } else if (state.playing && !state.buffering) {
            resuming = false
        }
    }

    override fun onMoved(place: Place) = last.moved(place)

    // Posted, because this arrives from inside the player that is about to be released.
    override fun onStopRequested() {
        main.post { stopPlayback(forget = true) }
    }

    // --- Playback ---

    /** A load from the app. The book is remembered once it has been accepted. */
    private fun loadFile(name: String) {
        try {
            load(LoadRequest.parse(JSONObject(files.read(name))))
            resuming = false
            last.keep(name)
        } finally {
            files.delete(name)
        }
    }

    private fun load(asked: LoadRequest) {
        val request = asked.copy(
            tracks = asked.tracks.map { it.copy(path = ownFile(it.path).path) },
            coverPath = asked.coverPath?.let { ownFile(it).path },
        )
        require(request.tracks.isNotEmpty()) { "The audiobook has no audio files" }
        // Leaves a file behind from the first play on, see Protocol.PREFERENCES.
        preferences.edit().putBoolean("used", true).apply()

        val engine = engine ?: AudiobookEngine(this, saved, this).also { engine = it }
        engine.load(request)
        val buttons = buttons(request)
        session?.setMediaButtonPreferences(buttons) ?: startSession(engine, buttons)

        val cover = request.coverPath ?: return
        background.execute {
            val artwork = try {
                Artwork.load(File(cover))
            } catch (e: Exception) {
                Log.w(TAG, "No cover for the lock screen", e)
                null
            }
            if (artwork != null) main.post { this.engine?.setArtwork(request.bookId, artwork) }
        }
    }

    private fun ownFile(path: String): File = AppFiles.inside(dataDir, path)
        ?: throw SecurityException("Only files in the app's own library can be played")

    private fun startSession(engine: AudiobookEngine, buttons: List<CommandButton>) {
        val builder = MediaSession.Builder(this, engine.player)
            .setId("audiobook")
            .setCallback(SessionCallback())
            .setMediaButtonPreferences(buttons)
        packageManager.getLaunchIntentForPackage(packageName)?.let {
            val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            builder.setSessionActivity(PendingIntent.getActivity(this, 0, it, flags))
        }
        session = builder.build().also(::addSession)
    }

    /** [forget] when the user is done with the book, rather than Android with the service. */
    private fun stopPlayback(forget: Boolean) {
        resuming = false
        endSession()
        // After the engine has reported its last place.
        if (forget) last.forget()
        cancelNotification()
        stopSelf()
        onStateChanged()
    }

    private fun endSession() {
        session?.let {
            session = null
            if (isSessionAdded(it)) removeSession(it)
            // Media3 takes the notification down, and the service out of the
            // foreground, for a session that is no longer added.
            onUpdateNotificationAsync(it, /* startInForegroundRequired= */ false)
            it.release()
            cancelNotification()
        }
        engine?.release()
        engine = null
    }

    private fun cancelNotification() = getSystemService(NotificationManager::class.java)
        .cancel(DefaultMediaNotificationProvider.DEFAULT_NOTIFICATION_ID)

    /**
     * Skipping sits next to play, since that is what a listener reaches for.
     * Chapters go in the extra slots, and stay on the headset's own next and
     * previous keys.
     */
    private fun buttons(request: LoadRequest): List<CommandButton> {
        val back = request.skipBackMs / 1000
        val forward = request.skipForwardMs / 1000
        return listOf(
            CommandButton.Builder(
                when (back) {
                    5L -> CommandButton.ICON_SKIP_BACK_5
                    10L -> CommandButton.ICON_SKIP_BACK_10
                    15L -> CommandButton.ICON_SKIP_BACK_15
                    30L -> CommandButton.ICON_SKIP_BACK_30
                    else -> CommandButton.ICON_SKIP_BACK
                }
            )
                .setPlayerCommand(Player.COMMAND_SEEK_BACK)
                .setDisplayName("Back $back seconds")
                .setSlots(CommandButton.SLOT_BACK)
                .build(),
            CommandButton.Builder(
                when (forward) {
                    5L -> CommandButton.ICON_SKIP_FORWARD_5
                    10L -> CommandButton.ICON_SKIP_FORWARD_10
                    15L -> CommandButton.ICON_SKIP_FORWARD_15
                    30L -> CommandButton.ICON_SKIP_FORWARD_30
                    else -> CommandButton.ICON_SKIP_FORWARD
                }
            )
                .setPlayerCommand(Player.COMMAND_SEEK_FORWARD)
                .setDisplayName("Forward $forward seconds")
                .setSlots(CommandButton.SLOT_FORWARD)
                .build(),
            CommandButton.Builder(CommandButton.ICON_PREVIOUS)
                .setPlayerCommand(Player.COMMAND_SEEK_TO_PREVIOUS)
                .setDisplayName("Previous chapter")
                .setSlots(CommandButton.SLOT_OVERFLOW)
                .build(),
            CommandButton.Builder(CommandButton.ICON_NEXT)
                .setPlayerCommand(Player.COMMAND_SEEK_TO_NEXT)
                .setDisplayName("Next chapter")
                .setSlots(CommandButton.SLOT_OVERFLOW)
                .build(),
        )
    }

    private class SessionCallback : MediaSession.Callback {
        override fun onConnectAsync(
            session: MediaSession,
            controller: ControllerInfo,
        ): ListenableFuture<ConnectionResult> {
            if (!mayControl(controller)) return Futures.immediateFuture(ConnectionResult.reject())
            return Futures.immediateFuture(
                AcceptedResultBuilder()
                    .setAvailableSessionCommands(ConnectionResult.DEFAULT_SESSION_COMMANDS)
                    // Cut down further by the player, see BookPlayer.COMMANDS.
                    .setAvailablePlayerCommands(ConnectionResult.DEFAULT_PLAYER_COMMANDS)
                    .build()
            )
        }

        /**
         * This app, the system, and apps the user or the system has let control
         * media. Before Android 9 the system doesn't say who is calling, and
         * turning those calls away would switch off the lock screen buttons.
         */
        private fun mayControl(controller: ControllerInfo) = controller.isTrusted ||
            (Build.VERSION.SDK_INT < Build.VERSION_CODES.P &&
                controller.packageName == ControllerInfo.LEGACY_CONTROLLER_PACKAGE_NAME)
    }

    private companion object {
        const val TAG = "Audiobook"
        const val PLACEHOLDER_NOTIFICATION_ID = 1002
        val PLAY_KEYS = setOf(
            KeyEvent.KEYCODE_MEDIA_PLAY,
            KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
            KeyEvent.KEYCODE_HEADSETHOOK,
        )
    }
}
