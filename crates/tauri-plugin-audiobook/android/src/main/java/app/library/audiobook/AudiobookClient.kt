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
import org.json.JSONObject

/** The app's end of the connection to AudiobookService. Main thread only. */
internal class AudiobookClient(private val context: Context, private val onState: (JSONObject) -> Unit) {
    class Request(val what: Int, val args: JSONObject, val done: (Result<JSONObject>) -> Unit)

    private val inbox = Messenger(Handler(Looper.getMainLooper(), ::onMessage))
    private var service: Messenger? = null
    private var connection: Connection? = null
    private val waiting = ArrayList<Request>()
    private val sent = LinkedHashMap<Int, Request>()
    private var lastId = 0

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
    }

    /** Lets go of the service. A book that is playing carries on, and the next call connects again. */
    fun disconnect(reason: String = "The app was closed") {
        // Also needed when bindService() returned false.
        connection?.let(context::unbindService)
        connection = null
        service = null
        failAll(reason)
    }

    private fun flush() {
        while (waiting.isNotEmpty()) {
            val service = service ?: return
            val request = waiting.removeAt(0)
            val id = ++lastId
            sent[id] = request
            val message = Protocol.message(request.what, id, request.args.toString())
            message.replyTo = inbox
            try {
                service.send(message)
            } catch (e: RemoteException) {
                sent.remove(id)
                request.done(Result.failure(e))
            }
        }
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
            // First in line, so the page also hears about whatever happens next.
            waiting.add(0, Request(Protocol.REGISTER, JSONObject()) { it.onSuccess(onState) })
            flush()
        }

        /** The service's process died. Android starts it again and calls onServiceConnected. */
        override fun onServiceDisconnected(name: ComponentName) {
            if (connection !== this) return
            service = null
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
    }
}
