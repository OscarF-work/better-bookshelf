package app.library.audiobook

data class Chapter(val title: String, val startMs: Long)

data class TrackPosition(val track: Int, val offsetMs: Long)

/**
 * The tracks laid end to end, and the chapters on top of them.
 *
 * Offsets come from the durations the library stored, never from the player:
 * saved positions and bookmarks were made with those, so a decoder that
 * measures a file a little differently must not move them.
 */
class GlobalTimeline(trackDurationsMs: List<Long>, chapters: List<Chapter>) {
    private val durations = trackDurationsMs.map { it.coerceAtLeast(0) }
    private val starts = durations.runningFold(0L, Long::plus)

    val durationMs: Long = starts.last()

    /** Sorted, inside the book, and never empty. */
    val chapters: List<Chapter> = chapters
        .filter { it.startMs in 0 until durationMs.coerceAtLeast(1) }
        .sortedBy { it.startMs }
        .ifEmpty { listOf(Chapter("", 0)) }

    init {
        require(durations.isNotEmpty()) { "An audiobook needs at least one track" }
    }

    fun clamp(positionMs: Long): Long = positionMs.coerceIn(0, durationMs)

    /** Where a global position is. The very end belongs to the last track. */
    fun locate(positionMs: Long): TrackPosition {
        val position = clamp(positionMs)
        val track = durations.indices.lastOrNull { starts[it] <= position && durations[it] > 0 } ?: 0
        return TrackPosition(track, position - starts[track])
    }

    /**
     * The global position for a place in a track. A file that runs longer than
     * its stored duration holds at the end of its slot until the next one
     * starts, so the position never goes backwards between tracks.
     */
    fun global(track: Int, offsetMs: Long): Long {
        val index = track.coerceIn(durations.indices)
        return starts[index] + offsetMs.coerceIn(0, durations[index])
    }

    fun chapterAt(positionMs: Long): Int =
        chapters.indexOfLast { it.startMs <= positionMs }.coerceAtLeast(0)

    fun chapterEnd(index: Int): Long = chapters.getOrNull(index + 1)?.startMs ?: durationMs

    /** Null in the last chapter: there is nothing to jump to. */
    fun nextChapter(positionMs: Long): Long? = chapters.firstOrNull { it.startMs > positionMs }?.startMs

    /** The start of this chapter, or of the one before when it has only just started. */
    fun previousChapter(positionMs: Long): Long {
        val index = chapterAt(positionMs)
        val start = chapters[index].startMs
        if (positionMs - start > RESTART_AFTER_MS) return start
        return if (index > 0) chapters[index - 1].startMs else 0
    }

    companion object {
        const val RESTART_AFTER_MS = 3_000L
    }
}
