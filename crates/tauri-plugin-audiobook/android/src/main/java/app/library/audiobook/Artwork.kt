package app.library.audiobook

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import java.io.ByteArrayOutputStream
import java.io.File

/**
 * The cover as a small JPEG. Artwork travels through binder with the rest of
 * the metadata, and a transaction over about 1 MB fails, so a full size cover
 * can't be handed over as it is.
 */
object Artwork {
    private const val MAX_SIDE = 512
    private const val MAX_BYTES = 150_000

    fun load(file: File): ByteArray? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
        val options = BitmapFactory.Options().apply {
            inSampleSize = sampleSize(bounds.outWidth, bounds.outHeight, MAX_SIDE)
        }
        val decoded = BitmapFactory.decodeFile(file.path, options) ?: return null
        val (width, height) = fit(decoded.width, decoded.height, MAX_SIDE)
        val scaled = Bitmap.createScaledBitmap(decoded, width, height, true)
        for (quality in intArrayOf(85, 65, 45)) {
            val out = ByteArrayOutputStream()
            if (!scaled.compress(Bitmap.CompressFormat.JPEG, quality, out)) return null
            if (out.size() <= MAX_BYTES) return out.toByteArray()
        }
        return null
    }

    /** The largest power of two that still leaves at least [max] on the longer side. */
    fun sampleSize(width: Int, height: Int, max: Int): Int {
        var size = 1
        while (maxOf(width, height) / (size * 2) >= max) size *= 2
        return size
    }

    fun fit(width: Int, height: Int, max: Int): Pair<Int, Int> {
        val longest = maxOf(width, height)
        if (longest <= max) return width to height
        fun scale(side: Int) = (side.toLong() * max / longest).toInt().coerceAtLeast(1)
        return scale(width) to scale(height)
    }
}
