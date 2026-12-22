package app.library.audiobook

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class GlobalTimelineTest {
    private val chapters = listOf(Chapter("One", 0), Chapter("Two", 8_000), Chapter("Three", 25_000))
    private val book = GlobalTimeline(listOf(10_000, 20_000, 5_000), chapters)

    @Test
    fun mapsBetweenTheBookAndItsTracks() {
        assertEquals(35_000, book.durationMs)
        assertEquals(TrackPosition(0, 0), book.locate(0))
        assertEquals(TrackPosition(0, 9_999), book.locate(9_999))
        assertEquals(TrackPosition(1, 0), book.locate(10_000))
        assertEquals(TrackPosition(2, 4_000), book.locate(34_000))
        for (position in 0L..35_000 step 500) {
            val at = book.locate(position)
            assertEquals(position, book.global(at.track, at.offsetMs))
        }
    }

    @Test
    fun staysInsideTheBook() {
        assertEquals(TrackPosition(0, 0), book.locate(-5))
        assertEquals(TrackPosition(2, 5_000), book.locate(35_000))
        assertEquals(TrackPosition(2, 5_000), book.locate(99_000))
    }

    @Test
    fun aTrackLongerThanItsStoredDurationHoldsAtItsEnd() {
        assertEquals(10_000, book.global(0, 10_250))
        assertEquals(35_000, book.global(2, 5_100))
        // So the first moment of the next track is not a step back.
        assertEquals(10_000, book.global(1, 0))
    }

    @Test
    fun skipsTracksWithoutADuration() {
        val gaps = GlobalTimeline(listOf(0, 1_000, 0, 1_000, 0), emptyList())
        assertEquals(TrackPosition(1, 0), gaps.locate(0))
        assertEquals(TrackPosition(3, 0), gaps.locate(1_000))
        assertEquals(TrackPosition(3, 1_000), gaps.locate(2_000))
        assertEquals(TrackPosition(0, 0), GlobalTimeline(listOf(0), emptyList()).locate(10))
    }

    @Test
    fun findsChapters() {
        assertEquals(0, book.chapterAt(7_999))
        assertEquals(1, book.chapterAt(8_000))
        assertEquals(2, book.chapterAt(35_000))
        assertEquals(8_000, book.chapterEnd(0))
        assertEquals(35_000, book.chapterEnd(2))
    }

    @Test
    fun nextJumpsToTheNextChapterOnly() {
        assertEquals(8_000L, book.nextChapter(0))
        assertEquals(25_000L, book.nextChapter(8_000))
        assertNull(book.nextChapter(30_000))
    }

    @Test
    fun previousRestartsTheChapterUnlessItJustStarted() {
        assertEquals(8_000, book.previousChapter(12_000))
        assertEquals(8_000, book.previousChapter(11_001))
        assertEquals(0, book.previousChapter(11_000))
        assertEquals(0, book.previousChapter(1_000))
    }

    @Test
    fun repairsAnOddChapterList() {
        val odd = GlobalTimeline(
            listOf(10_000),
            listOf(Chapter("Late", 12_000), Chapter("B", 6_000), Chapter("A", 2_000), Chapter("Before", -1))
        )
        assertEquals(listOf("A", "B"), odd.chapters.map { it.title })
        // Audio before the first chapter counts as part of it.
        assertEquals(0, odd.chapterAt(500))
        assertEquals(0, odd.previousChapter(3_000))
        assertEquals(listOf(Chapter("", 0)), GlobalTimeline(listOf(10_000), emptyList()).chapters)
    }
}
