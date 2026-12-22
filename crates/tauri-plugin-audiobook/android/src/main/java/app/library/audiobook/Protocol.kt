package app.library.audiobook

import android.os.Bundle
import android.os.Message
import org.json.JSONObject

/**
 * How the plugin, in the app's process, talks to the service in its own.
 * Messages carry JSON, which is what both ends speak anyway.
 */
internal object Protocol {
    const val ACTION_CONTROL = "app.library.audiobook.CONTROL"

    // To the service. arg1 is an id that comes back with the reply. LOAD only
    // carries the name of a file, see RequestFiles.
    const val REGISTER = 1
    const val LOAD = 2
    const val PLAY = 3
    const val PAUSE = 4
    const val STOP = 5
    const val SEEK = 6
    const val SET_SPEED = 7
    const val SET_SLEEP = 8
    const val GET_STATE = 9
    const val SAVED_POSITIONS = 10
    const val CLEAR_SAVED = 11
    const val UNREGISTER = 12

    // To the plugin.
    const val REPLY = 100
    const val FAILURE = 101
    const val STATE = 102

    /** The argument of LOAD. */
    const val FILE = "file"

    private const val BODY = "body"

    fun message(what: Int, id: Int, body: String): Message = Message.obtain().apply {
        this.what = what
        arg1 = id
        data = Bundle().apply { putString(BODY, body) }
    }

    fun body(message: Message): String = message.data.getString(BODY).orEmpty()

    fun json(message: Message): JSONObject = body(message).let { if (it.isEmpty()) JSONObject() else JSONObject(it) }

    /** Where the service keeps positions. Its file only exists once a book has been played. */
    const val PREFERENCES = "audiobook_positions"
}
