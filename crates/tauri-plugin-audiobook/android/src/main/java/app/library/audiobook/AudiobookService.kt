package app.library.audiobook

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
 * There are two ways in. The app's own plugin binds with ACTION_CONTROL, and
 * messages from any other uid are dropped. Everyone else goes through the media
 * session, which only knows the ordinary transport buttons, and only for the
 * system and apps that may control media. So no other app can choose what is
 * played, or read positions.
 */
@OptIn(UnstableApi::class)
class AudiobookService : MediaSessionService(), AudiobookEngine.Listener {
    private val main = Handler(Looper.getMainLooper())
    private val control = Messenger(Handler(Looper.getMainLooper(), ::onControlMessage))
    private val background = Executors.newSingleThreadExecutor()
    private val clients = LinkedHashMap<IBinder, Messenger>()
    private lateinit var saved: SavedPositions
    private lateinit var preferences: SharedPreferences
    private var engine: AudiobookEngine? = null
    private var session: MediaSession? = null
    private var lastSent = ""

    override fun onCreate() {
        super.onCreate()
        preferences = getSharedPreferences(Protocol.PREFERENCES, Context.MODE_PRIVATE)
        saved = SavedPositions(PreferenceStore(preferences), System::currentTimeMillis)
        setListener(object : Listener {
            override fun onForegroundServiceStartNotAllowedException() {
                engine?.fail("Android didn't allow playback to start in the background. Open the app and press play.")
            }
        })
    }

    override fun onBind(intent: Intent?): IBinder? {
        val binder = super.onBind(intent)
        return if (intent?.action == Protocol.ACTION_CONTROL) control.binder else binder
    }

    override fun onGetSession(controllerInfo: ControllerInfo): MediaSession? = session

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        super.onStartCommand(intent, flags, startId)
        // If the process dies there is no book left to go on with.
        return START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        // Not super's version: that one also stops a book that is only waiting for a phone call to end.
        if (engine?.wantsToPlay() != true) stopPlayback()
    }

    override fun onDestroy() {
        endSession()
        background.shutdown()
        clients.clear()
        super.onDestroy()
    }

    // --- The app's own channel ---

    private fun onControlMessage(message: Message): Boolean {
        // The service is exported, so anyone can get this binder.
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
            Protocol.REGISTER -> clients[client.binder] = client
            Protocol.LOAD -> load(LoadRequest.parse(args))
            Protocol.PLAY -> engine?.play()
            Protocol.PAUSE -> engine?.pause()
            Protocol.STOP -> stopPlayback()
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
        if (clients.isEmpty()) return
        val body = state().toJson().toString()
        // The player also reports things the page never sees, such as loading ahead.
        if (body == lastSent) return
        lastSent = body
        for (client in clients.values.toList()) send(client, Protocol.message(Protocol.STATE, 0, body))
    }

    // Posted, because this arrives from inside the player that is about to be released.
    override fun onStopRequested() {
        main.post(::stopPlayback)
    }

    // --- Playback ---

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

    private fun stopPlayback() {
        endSession()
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
            getSystemService(NotificationManager::class.java)
                .cancel(DefaultMediaNotificationProvider.DEFAULT_NOTIFICATION_ID)
        }
        engine?.release()
        engine = null
    }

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

    private class PreferenceStore(private val preferences: SharedPreferences) : TextStore {
        override fun all(): Map<String, String> =
            preferences.all.mapNotNull { (key, value) -> (value as? String)?.let { key to it } }.toMap()

        override fun get(key: String): String? = preferences.getString(key, null)
        override fun put(key: String, value: String) = preferences.edit().putString(key, value).apply()
        override fun remove(key: String) = preferences.edit().remove(key).apply()
    }

    private companion object {
        const val TAG = "Audiobook"
    }
}
