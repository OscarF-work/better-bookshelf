package app.library.audiobook

import android.app.Activity
import android.os.Handler
import android.os.Looper
import android.webkit.WebView
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import org.json.JSONArray
import org.json.JSONObject

/** Passes the page's calls to AudiobookService and its answers and state back. */
@TauriPlugin
class AudiobookPlugin(private val activity: Activity) : Plugin(activity) {
    private val main = Handler(Looper.getMainLooper())
    private val client = AudiobookClient(activity.applicationContext) { trigger("state", JSObject(it.toString())) }

    override fun load(webView: WebView) = listen()

    override fun onResume(activity: AppCompatActivity) = listen()

    /** Out of sight, the app can be frozen at any moment, see AudiobookClient.stopListening. */
    override fun onStop(activity: AppCompatActivity) {
        main.post { client.stopListening() }
    }

    override fun onDestroy(activity: AppCompatActivity) {
        main.post { client.disconnect() }
    }

    @Command
    fun load(invoke: Invoke) = send(invoke, Protocol.LOAD)

    @Command
    fun play(invoke: Invoke) = send(invoke, Protocol.PLAY)

    @Command
    fun pause(invoke: Invoke) = ask(invoke, Protocol.PAUSE, NOTHING_LOADED)

    @Command
    fun stop(invoke: Invoke) = ask(invoke, Protocol.STOP, NOTHING_LOADED)

    @Command
    fun seek(invoke: Invoke) = send(invoke, Protocol.SEEK)

    @Command
    fun setSpeed(invoke: Invoke) = send(invoke, Protocol.SET_SPEED)

    @Command
    fun setSleep(invoke: Invoke) = send(invoke, Protocol.SET_SLEEP)

    @Command
    fun getState(invoke: Invoke) = ask(invoke, Protocol.GET_STATE, NOTHING_LOADED)

    @Command
    fun savedPositions(invoke: Invoke) =
        ask(invoke, Protocol.SAVED_POSITIONS) { JSONObject().put("positions", JSONArray()) }

    @Command
    fun clearSaved(invoke: Invoke) = ask(invoke, Protocol.CLEAR_SAVED, NOTHING_LOADED)

    /** Also picks up a book that kept playing while the app was away. */
    private fun listen() {
        main.post {
            client.startListening()
            if (everPlayed()) client.connect()
        }
    }

    /** Answers on the spot when no book was ever played, which saves starting a process for nothing. */
    private fun ask(invoke: Invoke, what: Int, otherwise: () -> JSONObject) {
        main.post {
            if (client.connected || everPlayed()) {
                send(invoke, what)
            } else {
                invoke.resolve(JSObject(otherwise().toString()))
            }
        }
    }

    /**
     * Whether the service has ever written its preferences. Only the file's
     * presence is looked at: reading it from this process would give a copy
     * that goes stale. While it is being rewritten there is only the backup.
     */
    private fun everPlayed(): Boolean {
        val file = File(activity.applicationInfo.dataDir, "shared_prefs/${Protocol.PREFERENCES}.xml")
        return file.exists() || File("${file.path}.bak").exists()
    }

    private fun send(invoke: Invoke, what: Int) {
        val request = AudiobookClient.Request(what, invoke.getArgs()) { result ->
            result
                .onSuccess { invoke.resolve(JSObject(it.toString())) }
                .onFailure { invoke.reject(it.message) }
        }
        main.post { client.call(request) }
    }

    private companion object {
        val NOTHING_LOADED = { PlayerState.idle().toJson() }
    }
}
