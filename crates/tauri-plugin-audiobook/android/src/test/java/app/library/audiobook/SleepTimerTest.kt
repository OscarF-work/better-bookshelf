package app.library.audiobook

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class SleepTimerTest {
    private val timer = SleepTimer()

    @Test
    fun offDoesNothing() {
        timer.played(1_000_000)
        assertFalse(timer.expired(1_000_000))
        assertNull(timer.remainingMs(0, 1f))
        assertEquals(1f, timer.volume())
    }

    @Test
    fun countsOnlyTheTimeItIsTold() {
        timer.startTime(60_000)
        timer.played(20_000)
        assertEquals(40_000L, timer.remainingMs(0, 2f))
        assertFalse(timer.expired(0))
        timer.played(41_000)
        assertEquals(0L, timer.remainingMs(0, 1f))
        assertTrue(timer.expired(0))
    }

    @Test
    fun fadesInTheLastSeconds() {
        timer.startTime(60_000)
        assertEquals(1f, timer.volume())
        timer.played(56_000)
        assertEquals(0.5f, timer.volume())
        timer.played(4_000)
        assertEquals(0f, timer.volume())
        timer.off()
        assertEquals(1f, timer.volume())
    }

    @Test
    fun wakesForTheFadeAndThenOften() {
        timer.startTime(60_000)
        assertEquals(52_000, timer.nextCheckMs(0, 1f))
        timer.played(55_000)
        assertEquals(SleepTimer.FADE_STEP_MS, timer.nextCheckMs(0, 1f))
        timer.played(4_960)
        assertEquals(40, timer.nextCheckMs(0, 1f))
    }

    @Test
    fun stopsAtTheEndOfTheChapterWithoutFading() {
        timer.startChapter(90_000)
        assertEquals(30_000L, timer.remainingMs(30_000, 2f))
        assertEquals(30_000, timer.nextCheckMs(30_000, 2f))
        assertFalse(timer.expired(89_999))
        assertEquals(1f, timer.volume())
        assertTrue(timer.expired(90_000))
    }

    @Test
    fun refusesATimerWithoutALengthAndKeepsTheOldOne() {
        timer.startTime(60_000)
        assertThrows(IllegalArgumentException::class.java) { timer.startTime(0) }
        assertEquals(60_000L, timer.remainingMs(0, 1f))
        assertThrows(IllegalArgumentException::class.java) { SleepMode.of("nap") }
        assertEquals(SleepMode.CHAPTER, SleepMode.of("chapter"))
    }
}
