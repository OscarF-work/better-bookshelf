package app.library.audiobook

import android.content.Context
import android.util.Log
import java.io.File
import org.json.JSONException
import org.json.JSONObject

/** How far the last book got, and at what speed. */
data class Place(val bookId: Long, val positionMs: Long, val speed: Float) {
    fun encode() = "$bookId,$positionMs,$speed"

    companion object {
        fun decode(text: String): Place? {
            val parts = text.split(',')
            if (parts.size != 3) return null
            return Place(
                parts[0].toLongOrNull() ?: return null,
                parts[1].toLongOrNull() ?: return null,
                parts[2].toFloatOrNull()?.takeIf { it > 0 && it.isFinite() } ?: return null,
            )
        }
    }
}

/** The request again, from where the listener got to. */
fun LoadRequest.resumedAt(place: Place?): LoadRequest {
    val last = place?.takeIf { it.bookId == bookId }
    return copy(positionMs = last?.positionMs ?: positionMs, speed = last?.speed ?: speed, play = true)
}

/**
 * The book to go on with when play is pressed after the service's process has
 * died. SavedPositions can't be used for this: the app empties it.
 *
 * Only for the service's process, since SharedPreferences aren't shared.
 */
class LastBook(private val root: File, private val files: RequestFiles, private val store: TextStore) {
    val exists: Boolean get() = files.hasKept

    fun keep(file: String) = files.keep(file)

    fun moved(place: Place) = store.put(KEY, place.encode())

    fun forget() {
        files.forget()
        store.remove(KEY)
    }

    /** Null, and forgotten, when there is none or its files are no longer there. */
    fun find(): LoadRequest? {
        val request = files.readKept()?.let(::parse)?.takeIf { request ->
            request.tracks.isNotEmpty() && request.tracks.all { AppFiles.inside(root, it.path)?.isFile == true }
        }
        if (request == null) forget()
        return request?.resumedAt(store.get(KEY)?.let(Place::decode))
    }

    private fun parse(text: String): LoadRequest? = try {
        LoadRequest.parse(JSONObject(text))
    } catch (e: JSONException) {
        Log.w("Audiobook", "The last book can't be read back", e)
        null
    }

    companion object {
        private const val KEY = "last"

        fun of(context: Context) = LastBook(
            context.dataDirectory(),
            requestFiles(context),
            PreferenceStore(context.getSharedPreferences(Protocol.PREFERENCES, Context.MODE_PRIVATE)),
        )

        /** Not backed up: the paths would mean nothing on another phone. */
        fun requestFiles(context: Context) = RequestFiles(File(context.noBackupFilesDir, "audiobook"))

        private fun Context.dataDirectory() = File(applicationInfo.dataDir)
    }
}
