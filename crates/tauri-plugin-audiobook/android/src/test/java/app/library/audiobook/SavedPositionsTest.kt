package app.library.audiobook

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SavedPositionsTest {
    private class MemoryStore : TextStore {
        val values = HashMap<String, String>()
        override fun all(): Map<String, String> = values
        override fun get(key: String) = values[key]
        override fun put(key: String, value: String) { values[key] = value }
        override fun remove(key: String) { values.remove(key) }
    }

    private val store = MemoryStore()
    private var clock = 1_000L
    private val saved = SavedPositions(store) { clock }

    @Test
    fun keepsTheLatestPositionOfEachBook() {
        saved.save(2, 10, 100)
        saved.save(1, 20, 200)
        clock = 2_000
        saved.save(2, 30, 100)
        assertEquals(
            listOf(SavedPosition(1, 20, 200, 1_000), SavedPosition(2, 30, 100, 2_000)),
            saved.all()
        )
        assertEquals(saved.all(), SavedPositions(store) { 0 }.all())
    }

    @Test
    fun clearKeepsASaveThatLandedAfterTheAppLooked() {
        saved.save(1, 10, 100)
        val seen = saved.all().single()
        clock = 6_000
        saved.save(1, 20, 100)
        assertFalse(saved.clear(1, seen.at))
        assertEquals(20, saved.all().single().positionMs)
        assertTrue(saved.clear(1, saved.all().single().at))
        assertTrue(saved.all().isEmpty())
        assertFalse(saved.clear(1, 9_999))
    }

    @Test
    fun clearIsStillRightWhenTheClockStandsStillOrGoesBack() {
        saved.save(1, 10, 100)
        val seen = saved.all().single()
        saved.save(1, 20, 100)
        assertFalse(saved.clear(1, seen.at))
        clock = 5
        saved.save(1, 30, 100)
        assertFalse(saved.clear(1, seen.at + 1))
        // Also across a clear: a late answer about the old save must not match the new one.
        val last = saved.all().single()
        assertTrue(saved.clear(1, last.at))
        saved.save(1, 40, 100)
        assertFalse(saved.clear(1, last.at))
    }

    @Test
    fun ignoresWhatItDidNotWrite() {
        store.put("book.1", "garbage")
        store.put("book.x", "1,2,3")
        store.put("other", "1,2,3")
        assertTrue(saved.all().isEmpty())
        saved.save(1, 5, 10)
        assertEquals(1, saved.all().size)
    }

    @Test
    fun savesEveryFewSecondsAndOnDemandButNeverTheSamePlaceTwice() {
        val schedule = SaveSchedule(savedMs = 500, savedAtElapsedMs = 0)
        assertFalse(schedule.due(500, 60_000, force = true))
        assertFalse(schedule.due(1_500, 4_999, force = false))
        assertTrue(schedule.due(1_500, 5_000, force = false))
        assertFalse(schedule.due(2_500, 6_000, force = false))
        assertTrue(schedule.due(2_500, 6_000, force = true))
        assertFalse(schedule.due(2_500, 60_000, force = true))
    }
}
