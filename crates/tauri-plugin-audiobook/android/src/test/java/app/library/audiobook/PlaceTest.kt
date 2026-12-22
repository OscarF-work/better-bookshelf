package app.library.audiobook

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PlaceTest {
    private val request = LoadRequest(
        7, "Dune", "Frank Herbert", null, listOf(Track("/a.mp3", 10_000)), emptyList(),
        positionMs = 1_000, speed = 1f, skipBackMs = 15_000, skipForwardMs = 30_000, play = false,
    )

    @Test
    fun survivesBeingWrittenDown() {
        val place = Place(7, 1_234_567, 1.25f)
        assertEquals(place, Place.decode(place.encode()))
    }

    @Test
    fun ignoresWhatItCannotRead() {
        for (text in listOf("", "7", "7,1", "7,x,1.0", "7,1,NaN", "7,1,0", "7,1,1,1")) {
            assertNull(text, Place.decode(text))
        }
    }

    @Test
    fun resumesWhereTheListenerGotToAtTheirSpeed() {
        val resumed = request.resumedAt(Place(7, 6_000, 1.5f))
        assertEquals(request.copy(positionMs = 6_000, speed = 1.5f, play = true), resumed)
    }

    @Test
    fun aPlaceInAnotherBookDoesNotCount() {
        assertEquals(request.copy(play = true), request.resumedAt(Place(8, 6_000, 1.5f)))
        assertEquals(request.copy(play = true), request.resumedAt(null))
    }
}
