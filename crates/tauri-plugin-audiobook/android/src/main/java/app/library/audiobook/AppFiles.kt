package app.library.audiobook

import java.io.File
import java.io.IOException

object AppFiles {
    /**
     * The real file behind a path, or null when it is outside the root. Both
     * sides are resolved first, so neither ".." nor a symlink gets out.
     */
    fun inside(root: File, path: String): File? = try {
        val file = File(path).canonicalFile
        if (File(path).isAbsolute && file.path.startsWith(root.canonicalPath + File.separator)) file else null
    } catch (_: IOException) {
        null
    }
}
