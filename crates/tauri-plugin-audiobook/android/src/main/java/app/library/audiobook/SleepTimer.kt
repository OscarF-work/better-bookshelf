package app.library.audiobook

enum class SleepMode(val wire: String) {
    OFF("off"),
    TIME("time"),
    CHAPTER("chapter");

    companion object {
        fun of(wire: String): SleepMode = entries.firstOrNull { it.wire == wire }
            ?: throw IllegalArgumentException("Unknown sleep timer mode: $wire")
    }
}

/**
 * Decides when to stop for the night. It has no clock of its own: the engine
 * reports how long it has been playing, so a pause also pauses the countdown.
 */
class SleepTimer {
    var mode = SleepMode.OFF
        private set
    private var leftMs = 0L
    private var chapterEndMs = 0L

    fun off() {
        mode = SleepMode.OFF
    }

    fun startTime(ms: Long) {
        require(ms > 0) { "The sleep timer needs a length" }
        mode = SleepMode.TIME
        leftMs = ms
    }

    /** Also called again after a seek, so it always means the chapter being heard. */
    fun startChapter(endMs: Long) {
        mode = SleepMode.CHAPTER
        chapterEndMs = endMs
    }

    fun played(elapsedMs: Long) {
        if (mode == SleepMode.TIME) leftMs = (leftMs - elapsedMs).coerceAtLeast(0)
    }

    fun expired(positionMs: Long): Boolean = when (mode) {
        SleepMode.OFF -> false
        SleepMode.TIME -> leftMs == 0L
        SleepMode.CHAPTER -> positionMs >= chapterEndMs
    }

    /** Fades out before a timed stop. The end of a chapter should be heard in full. */
    fun volume(): Float =
        if (mode == SleepMode.TIME) (leftMs.toFloat() / FADE_MS).coerceIn(0f, 1f) else 1f

    /** Real time left, or null when off. */
    fun remainingMs(positionMs: Long, speed: Float): Long? = when (mode) {
        SleepMode.OFF -> null
        SleepMode.TIME -> leftMs
        SleepMode.CHAPTER -> realTime(chapterEndMs - positionMs, speed)
    }

    /** How soon to look again, so that a fade is smooth and a stop is on time. */
    fun nextCheckMs(positionMs: Long, speed: Float): Long = when (mode) {
        SleepMode.OFF -> Long.MAX_VALUE
        SleepMode.TIME -> if (leftMs > FADE_MS) leftMs - FADE_MS else minOf(leftMs, FADE_STEP_MS)
        SleepMode.CHAPTER -> realTime(chapterEndMs - positionMs, speed)
    }

    companion object {
        const val FADE_MS = 8_000L
        const val FADE_STEP_MS = 100L

        fun realTime(bookMs: Long, speed: Float): Long =
            (bookMs.coerceAtLeast(0) / speed.coerceAtLeast(0.01f)).toLong()
    }
}
