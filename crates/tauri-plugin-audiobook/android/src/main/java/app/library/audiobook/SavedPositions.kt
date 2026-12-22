package app.library.audiobook

data class SavedPosition(val bookId: Long, val positionMs: Long, val durationMs: Long, val at: Long)

/** The part of SharedPreferences this needs, so the rules can be tested without Android. */
interface TextStore {
    fun all(): Map<String, String>
    fun get(key: String): String?
    fun put(key: String, value: String)
    fun remove(key: String)
}

/**
 * Positions waiting for the app to pick up, one per book. The app may be
 * frozen or gone while a book plays, so the service writes here and the app
 * collects them later.
 */
class SavedPositions(private val store: TextStore, private val now: () -> Long) {
    private val lastAt = HashMap<Long, Long>()

    fun save(bookId: Long, positionMs: Long, durationMs: Long) {
        // Stamps for one book only ever go up, even if the clock is set back:
        // clear() tells an old save from a new one by them.
        val previous = maxOf(read(bookId)?.at ?: 0, lastAt[bookId] ?: 0)
        val at = maxOf(now(), previous + 1)
        lastAt[bookId] = at
        store.put(key(bookId), "$positionMs,$durationMs,$at")
    }

    fun all(): List<SavedPosition> = store.all().keys
        .mapNotNull { it.removePrefix(PREFIX).toLongOrNull() }
        .mapNotNull(::read)
        .sortedBy { it.bookId }

    /** Forgets a position the app has taken, unless a newer one has landed since it looked. */
    fun clear(bookId: Long, at: Long): Boolean {
        val saved = read(bookId) ?: return false
        if (saved.at > at) return false
        lastAt[bookId] = saved.at
        store.remove(key(bookId))
        return true
    }

    private fun read(bookId: Long): SavedPosition? {
        val parts = store.get(key(bookId))?.split(',')?.map { it.toLongOrNull() ?: return null }
        if (parts?.size != 3) return null
        return SavedPosition(bookId, parts[0], parts[1], parts[2])
    }

    private fun key(bookId: Long) = "$PREFIX$bookId"

    private companion object {
        const val PREFIX = "book."
    }
}

/**
 * Decides when a position is worth writing. One that hasn't moved is skipped:
 * saving it again would stamp it as new, and it could then replace progress
 * that came in from another device while this one sat paused.
 */
class SaveSchedule(private var savedMs: Long, private var savedAtElapsedMs: Long) {
    fun due(positionMs: Long, elapsedMs: Long, force: Boolean): Boolean {
        if (positionMs == savedMs) return false
        if (!force && elapsedMs - savedAtElapsedMs < INTERVAL_MS) return false
        savedMs = positionMs
        savedAtElapsedMs = elapsedMs
        return true
    }

    companion object {
        const val INTERVAL_MS = 5_000L
    }
}
