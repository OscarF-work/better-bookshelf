package app.library.audiobook

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.RemoteException
import java.io.IOException
import org.json.JSONObject

/** The app's end of the connection to AudiobookService. Main thread only. */
internal class AudiobookClient(private val context: Context, private val onState: (JSONObject) -> Unit) {
    class Request(val what: Int, val args: JSONObject, val done: (Result<JSONObject>) -> Unit)

    private val main = Handler(Looper.getMainLooper())
    private val inbox = Messenger(Handler(Looper.getMainLooper(), ::onMessage))
    private val files = LastBook.requestFiles(context)
    private var service: Messenger? = null
    private var connection: Connection? = null
    private val waiting = ArrayList<Request>()
    private val sent = LinkedHashMap<Int, Request>()
    private var lastId = 0

    /** Whether the page wants to hear about changes, and whether the service has been told. */
    private var listening = false
    private var registered = false

    val connected get() = service != null

    fun connect() {
        if (connection != null) return
        val fresh = Connection()
        val intent = Intent(context, AudiobookService::class.java).setAction(Protocol.ACTION_CONTROL)
        connection = fresh
        if (!context.bindService(intent, fresh, Context.BIND_AUTO_CREATE)) disconnect(LOST)
    }

    fun call(request: Request) {
        waiting += request
        connect()
        flush()
        if (request in waiting) main.postDelayed({ expire(request) }, CONNECT_TIMEOUT_MS)
    }

    /** The service answers with the state as it is now, which goes to the page like any change. */
    fun startListening() {
        listening = true
        register()
    }

    /**
     * To be called when the app goes out of sight. Android may freeze its
     * process from then on. Messages to a frozen process pile up, and once
     * there is no more room for them Android kills it. Calls still work.
     */
    fun stopListening() {
        listening = false
        if (!registered) return
        registered = false
        waiting += Request(Protocol.UNREGISTER, JSONObject()) {}
        flush()
    }

    /** Lets go of the service. A book that is playing carries on, and the next call connects again. */
    fun disconnect(reason: String = "The app was closed") {
        unbind()
        failAll(reason)
    }

    private fun unbind() {
        // Also needed when bindService() returned false.
        connection?.let(context::unbindService)
        connection = null
        service = null
        registered = false
    }

    private fun register() {
        if (!listening || registered || service == null) return
        registered = true
        // First in line, so the page also hears about whatever happens next.
        waiting.add(0, Request(Protocol.REGISTER, JSONObject()) { it.onSuccess(onState) })
        flush()
    }

    private fun expire(request: Request) {
        if (!waiting.remove(request)) return
        // This connection may never come. Without it, the next call asks for a new one.
        unbind()
        if (waiting.isNotEmpty()) connect()
        request.done(Result.failure(Exception(TOO_SLOW)))
    }

    private fun flush() {
        while (waiting.isNotEmpty()) {
            val service = service ?: return
            val request = waiting.removeAt(0)
            val id = ++lastId
            sent[id] = request
            var file: String? = null
            try {
                val args = if (request.what == Protocol.LOAD) {
                    file = files.write(request.args.toString())
                    JSONObject().put(Protocol.FILE, file)
                } else {
                    request.args
                }
                val message = Protocol.message(request.what, id, args.toString())
                message.replyTo = inbox
                service.send(message)
            } catch (e: RemoteException) {
                file?.let(files::delete)
                fail(id, e)
            } catch (e: IOException) {
                fail(id, Exception("The audiobook couldn't be handed to the player: ${e.message}", e))
            }
        }
    }

    private fun fail(id: Int, cause: Exception) {
        sent.remove(id)?.done?.invoke(Result.failure(cause))
    }

    private fun onMessage(message: Message): Boolean {
        when (message.what) {
            Protocol.STATE -> onState(Protocol.json(message))
            Protocol.REPLY -> sent.remove(message.arg1)?.done?.invoke(Result.success(Protocol.json(message)))
            Protocol.FAILURE ->
                sent.remove(message.arg1)?.done?.invoke(Result.failure(Exception(Protocol.body(message))))
        }
        return true
    }

    private fun failAll(reason: String) {
        val failed = sent.values + waiting
        sent.clear()
        waiting.clear()
        for (request in failed) request.done(Result.failure(Exception(reason)))
    }

    private inner class Connection : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, binder: IBinder) {
            if (connection !== this) return
            service = Messenger(binder)
            registered = false
            register()
            flush()
        }

        /** The service's process died. Android starts it again and calls onServiceConnected. */
        override fun onServiceDisconnected(name: ComponentName) {
            if (connection !== this) return
            service = null
            registered = false
            failAll(LOST)
            onState(PlayerState.idle(LOST).toJson())
        }

        override fun onBindingDied(name: ComponentName) {
            if (connection === this) disconnect(LOST)
        }

        override fun onNullBinding(name: ComponentName) {
            if (connection === this) disconnect(LOST)
        }
    }

    private companion object {
        const val LOST = "Audiobook playback stopped unexpectedly"
        const val TOO_SLOW = "The audiobook player didn't start in time. Try again."
        const val CONNECT_TIMEOUT_MS = 10_000L
    }
}
