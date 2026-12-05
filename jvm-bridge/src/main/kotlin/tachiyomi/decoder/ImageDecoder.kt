package tachiyomi.decoder

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Rect
import java.io.InputStream

class ImageDecoder private constructor(
    private var bitmap: Bitmap?,
) {
    fun getWidth(): Int = bitmap!!.getWidth()

    fun getHeight(): Int = bitmap!!.getHeight()

    fun recycle() {
        bitmap = null
    }

    @JvmOverloads
    fun decode(
        region: Rect? = Rect(0, 0, getWidth(), getHeight()),
        sampleSize: Int = 1,
    ): Bitmap? {
        val current = bitmap ?: return null
        val cropped = if (region == null ||
            (region.left == 0 && region.top == 0 && region.width() == getWidth() && region.height() == getHeight())
        ) {
            current
        } else {
            Bitmap.createBitmap(current, region.left, region.top, region.width(), region.height())
        }
        val step = sampleSize.coerceAtLeast(1)
        return if (step == 1) {
            cropped
        } else {
            Bitmap.createScaledBitmap(
                cropped,
                (cropped.getWidth() / step).coerceAtLeast(1),
                (cropped.getHeight() / step).coerceAtLeast(1),
                true,
            )
        }
    }

    companion object {
        @JvmStatic
        @JvmOverloads
        fun newInstance(
            stream: InputStream,
            cropBorders: Boolean = false,
            displayProfile: ByteArray? = null,
        ): ImageDecoder? = BitmapFactory.decodeStream(stream)?.let(::ImageDecoder)
    }
}
