package app.library.audiobook

import org.junit.Assert.assertEquals
import org.junit.Test

class ArtworkTest {
    @Test
    fun shrinksLargeCoversAndLeavesSmallOnes() {
        assertEquals(1, Artwork.sampleSize(600, 900, 512))
        assertEquals(4, Artwork.sampleSize(3_000, 2_000, 512))
        assertEquals(512 to 341, Artwork.fit(3_000, 2_000, 512))
        assertEquals(341 to 512, Artwork.fit(2_000, 3_000, 512))
        assertEquals(300 to 200, Artwork.fit(300, 200, 512))
        assertEquals(512 to 1, Artwork.fit(9_000, 2, 512))
    }
}
