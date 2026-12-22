package app.library.audiobook

import org.json.JSONObject

data class Track(val path: String, val durationMs: Long)

data class LoadRequest(
    val bookId: Long,
    val title: String,
    val author: String,
    val coverPath: String?,
    val tracks: List<Track>,
    val chapters: List<Chapter>,
    val positionMs: Long,
    val speed: Float,
    val skipBackMs: Long,
    val skipForwardMs: Long,
    val play: Boolean,
) {
    companion object {
        fun parse(json: JSONObject) = LoadRequest(
            bookId = json.getLong("bookId"),
            title = json.getString("title"),
            author = json.text("author").orEmpty(),
            coverPath = json.text("coverPath"),
            tracks = json.objects("tracks") { Track(it.getString("path"), it.getLong("durationMs")) },
            chapters = json.objects("chapters") { Chapter(it.text("title").orEmpty(), it.getLong("startMs")) },
            positionMs = json.getLong("positionMs"),
            speed = json.getDouble("speed").toFloat(),
            skipBackMs = json.getLong("skipBackMs"),
            skipForwardMs = json.getLong("skipForwardMs"),
            play = json.getBoolean("play"),
        )

        // optString() turns a JSON null into the text "null".
        private fun JSONObject.text(key: String): String? = if (isNull(key)) null else getString(key)

        private fun <T> JSONObject.objects(key: String, read: (JSONObject) -> T): List<T> {
            val array = getJSONArray(key)
            return (0 until array.length()).map { read(array.getJSONObject(it)) }
        }
    }
}

data class PlayerState(
    val bookId: Long?,
    val positionMs: Long,
    val durationMs: Long,
    val playing: Boolean,
    val buffering: Boolean,
    val speed: Float,
    val ended: Boolean,
    val error: String?,
    val sleepMode: SleepMode,
    val sleepRemainingMs: Long?,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("bookId", bookId ?: JSONObject.NULL)
        .put("positionMs", positionMs)
        .put("durationMs", durationMs)
        .put("playing", playing)
        .put("buffering", buffering)
        // Through text, so that 1.2f arrives as 1.2 and not 1.2000000476837158.
        .put("speed", speed.toString().toDouble())
        .put("ended", ended)
        .put("error", error ?: JSONObject.NULL)
        .put(
            "sleep",
            JSONObject()
                .put("mode", sleepMode.wire)
                .put("remainingMs", sleepRemainingMs ?: JSONObject.NULL),
        )

    companion object {
        /** Nothing is loaded. */
        fun idle(error: String? = null) =
            PlayerState(null, 0, 0, false, false, 1f, false, error, SleepMode.OFF, null)
    }
}
