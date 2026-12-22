package app.library.audiobook

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class AppFilesTest {
    @get:Rule
    val folder = TemporaryFolder()

    @Test
    fun onlyLetsThroughFilesUnderTheRoot() {
        val root = folder.newFolder("app")
        val book = File(root, "Library/book.mp3").apply { parentFile!!.mkdirs(); writeText("x") }
        val other = folder.newFolder("app-other").resolve("secret.mp3").apply { writeText("x") }
        Files.createSymbolicLink(root.toPath().resolve("link.mp3"), other.toPath())
        val alias = Files.createSymbolicLink(folder.root.toPath().resolve("alias"), root.toPath()).toFile()

        assertEquals(book.canonicalFile, AppFiles.inside(root, book.path))
        // Android reaches the same directory by /data/data and /data/user/0.
        assertEquals(book.canonicalFile, AppFiles.inside(alias, book.path))
        assertEquals(book.canonicalFile, AppFiles.inside(root, "$alias/Library/book.mp3"))
        // Missing files pass, and are reported by the player.
        assertEquals(File(root.canonicalFile, "gone.mp3"), AppFiles.inside(root, "$root/gone.mp3"))

        assertNull(AppFiles.inside(root, other.path))
        assertNull(AppFiles.inside(root, "$root/../app-other/secret.mp3"))
        assertNull(AppFiles.inside(root, "$root/link.mp3"))
        assertNull(AppFiles.inside(root, root.path))
        assertNull(AppFiles.inside(root, "book.mp3"))
        assertNull(AppFiles.inside(root, "file://${book.path}"))
    }
}
