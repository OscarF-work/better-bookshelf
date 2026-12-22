package app.library.audiobook

import java.io.File
import java.io.IOException
import java.util.UUID

/**
 * Load requests, passed from the app's process to the service's as files. A
 * book with thousands of chapters doesn't fit in a binder message. The file of
 * the last book that loaded is kept, so that it can be resumed later.
 *
 * Every request gets a file of its own, complete before its name is sent, so
 * two loads in a row can't mix.
 */
class RequestFiles(private val dir: File) {
    private val kept = File(dir, "last.json")

    val hasKept: Boolean get() = kept.exists()

    /** Returns the name to read it back by. */
    fun write(body: String): String {
        if (!dir.isDirectory && !dir.mkdirs() && !dir.isDirectory) throw IOException("Can't create ${dir.name}")
        sweep()
        val file = File(dir, "$PREFIX${UUID.randomUUID()}$SUFFIX")
        try {
            file.writeText(body)
        } catch (e: IOException) {
            file.delete()
            throw e
        }
        return file.name
    }

    fun read(name: String): String = incoming(name).readText()

    fun delete(name: String) {
        incoming(name).delete()
    }

    /** Makes this the request that readKept() returns, in one step. */
    fun keep(name: String) {
        // Better no book to resume than the one before.
        if (!incoming(name).renameTo(kept)) forget()
    }

    fun readKept(): String? = try {
        kept.readText()
    } catch (_: IOException) {
        null
    }

    fun forget() {
        kept.delete()
    }

    private fun incoming(name: String): File {
        require(name.startsWith(PREFIX) && name.endsWith(SUFFIX) && '/' !in name) { "Not a load request: $name" }
        return File(dir, name)
    }

    /** Whatever a process left behind when it died between writing and reading. */
    private fun sweep() {
        val old = System.currentTimeMillis() - ABANDONED_MS
        dir.listFiles { file -> file.name.startsWith(PREFIX) && file.lastModified() < old }?.forEach(File::delete)
    }

    private companion object {
        const val PREFIX = "load-"
        const val SUFFIX = ".json"
        const val ABANDONED_MS = 10 * 60_000L
    }
}
