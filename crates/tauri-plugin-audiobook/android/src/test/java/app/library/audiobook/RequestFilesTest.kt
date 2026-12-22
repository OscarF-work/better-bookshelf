package app.library.audiobook

import java.io.File
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class RequestFilesTest {
    private val root = Files.createTempDirectory("requests").toFile()
    private val dir = File(root, "audiobook")
    private val files = RequestFiles(dir)

    @After
    fun cleanUp() {
        root.deleteRecursively()
    }

    @Test
    fun twoLoadsInARowKeepTheirOwnText() {
        val first = files.write("one")
        val second = files.write("two, “quoted”")
        assertNotEquals(first, second)
        assertEquals("one", files.read(first))
        files.delete(first)
        assertEquals("two, “quoted”", files.read(second))
    }

    @Test
    fun theLastKeptRequestReplacesTheOneBefore() {
        assertFalse(files.hasKept)
        assertNull(files.readKept())
        files.keep(files.write("one"))
        files.keep(files.write("two"))
        assertTrue(files.hasKept)
        assertEquals("two", files.readKept())
        assertEquals("nothing left lying around", 1, dir.list()!!.size)
        files.forget()
        assertNull(files.readKept())
    }

    @Test
    fun aRequestThatIsGoneLeavesNothingToResume() {
        files.keep(files.write("one"))
        val lost = files.write("two")
        files.delete(lost)
        files.keep(lost)
        assertFalse(files.hasKept)
    }

    @Test
    fun onlyReadsRequests() {
        files.keep(files.write("one"))
        File(root, "load-secret.json").writeText("no")
        for (name in listOf("last.json", "load-/../../load-secret.json", "/etc/passwd", "")) {
            assertThrows(name, IllegalArgumentException::class.java) { files.read(name) }
        }
    }

    @Test
    fun clearsAwayAbandonedRequestsButNotFreshOnes() {
        val abandoned = files.write("old")
        File(dir, abandoned).setLastModified(System.currentTimeMillis() - 3_600_000)
        val fresh = files.write("new")
        files.write("newer")
        assertFalse(File(dir, abandoned).exists())
        assertEquals("new", files.read(fresh))
    }
}
