package ca.mpreg.imagedecoder

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import java.io.InputStream
import java.nio.ByteBuffer

class ImageDecoder private constructor(
    private var bitmap: Bitmap?,
) : AutoCloseable {
    fun isHdr(): Boolean = false

    fun decodeNext(): Frame? {
        val current = bitmap ?: return null
        bitmap = null
        val buffer = ByteBuffer.allocate(current.getWidth() * current.getHeight() * 4)
        current.copyPixelsToBuffer(buffer)
        buffer.flip()
        return Frame(current.getWidth(), current.getHeight(), buffer)
    }

    override fun close() {
        bitmap = null
    }

    class Frame internal constructor(
        val width: Int,
        val height: Int,
        val image: ByteBuffer,
    )

    companion object {
        @JvmStatic
        @JvmOverloads
        fun open(stream: InputStream, cropBorders: Boolean = false): ImageDecoder? =
            BitmapFactory.decodeStream(stream)?.let(::ImageDecoder)
    }
}
