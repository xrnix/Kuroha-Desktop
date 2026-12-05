package android.graphics

import java.awt.AlphaComposite
import java.awt.Color
import java.awt.Graphics2D
import java.awt.RenderingHints
import java.awt.image.BufferedImage
import java.awt.image.DataBufferInt
import java.io.ByteArrayInputStream
import java.io.FileInputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.nio.Buffer
import java.nio.ByteBuffer
import java.nio.IntBuffer
import javax.imageio.IIOImage
import javax.imageio.ImageIO
import javax.imageio.ImageWriteParam

class Bitmap internal constructor(
    internal val image: BufferedImage,
    config: Config?,
) {
    enum class Config { ALPHA_8, RGB_565, ARGB_4444, ARGB_8888, RGBA_F16, HARDWARE }
    enum class CompressFormat { JPEG, PNG, WEBP, WEBP_LOSSY, WEBP_LOSSLESS }

    private val config: Config = config ?: Config.ARGB_8888

    fun getWidth(): Int = image.width

    fun getHeight(): Int = image.height

    fun getConfig(): Config = config

    fun isMutable(): Boolean = true

    fun isRecycled(): Boolean = false

    fun hasAlpha(): Boolean = true

    fun getByteCount(): Int = getWidth() * getHeight() * 4

    fun getRowBytes(): Int = getWidth() * 4

    fun recycle() {}

    fun copy(config: Config, isMutable: Boolean): Bitmap =
        createBitmap(this, 0, 0, getWidth(), getHeight())

    fun getPixel(x: Int, y: Int): Int = image.getRGB(x, y)

    fun setPixel(x: Int, y: Int, color: Int) = image.setRGB(x, y, color)

    fun eraseColor(color: Int) {
        val g = image.createGraphics()
        g.composite = AlphaComposite.Src
        g.color = Color(color, true)
        g.fillRect(0, 0, getWidth(), getHeight())
        g.dispose()
    }

    fun getPixels(pixels: IntArray, offset: Int, stride: Int, x: Int, y: Int, width: Int, height: Int) {
        image.getRGB(x, y, width, height, pixels, offset, stride)
    }

    fun setPixels(pixels: IntArray, offset: Int, stride: Int, x: Int, y: Int, width: Int, height: Int) {
        image.setRGB(x, y, width, height, pixels, offset, stride)
    }

    private fun directIntRaster(): IntArray? {
        if (image.type != BufferedImage.TYPE_INT_ARGB) return null
        return (image.raster.dataBuffer as? DataBufferInt)?.data
    }

    fun copyPixelsFromBuffer(src: Buffer) {
        val w = getWidth()
        val h = getHeight()
        val total = w * h
        val direct = directIntRaster()
        val pixels = direct ?: IntArray(total)

        when (src) {
            is ByteBuffer -> {
                var i = 0
                while (i < total && src.remaining() >= 4) {
                    val r = src.get().toInt() and 0xFF
                    val g = src.get().toInt() and 0xFF
                    val b = src.get().toInt() and 0xFF
                    val a = src.get().toInt() and 0xFF
                    pixels[i++] = (a shl 24) or (r shl 16) or (g shl 8) or b
                }
            }
            is IntBuffer -> {
                var i = 0
                while (i < total && src.hasRemaining()) {
                    val v = src.get()
                    pixels[i++] = (v and 0xFF00FF00.toInt()) or ((v and 0xFF) shl 16) or ((v ushr 16) and 0xFF)
                }
            }
            else -> Unit
        }

        if (direct == null) {
            image.setRGB(0, 0, w, h, pixels, 0, w)
        }
    }

    fun copyPixelsToBuffer(dst: Buffer) {
        val w = getWidth()
        val h = getHeight()
        val total = w * h
        val pixels = directIntRaster() ?: image.getRGB(0, 0, w, h, null, 0, w)

        when (dst) {
            is ByteBuffer -> {
                var i = 0
                while (i < total && dst.remaining() >= 4) {
                    val v = pixels[i++]
                    dst.put((v ushr 16).toByte())
                    dst.put((v ushr 8).toByte())
                    dst.put(v.toByte())
                    dst.put((v ushr 24).toByte())
                }
            }
            is IntBuffer -> {
                var i = 0
                while (i < total && dst.hasRemaining()) {
                    val v = pixels[i++]
                    dst.put((v and 0xFF00FF00.toInt()) or ((v and 0xFF) shl 16) or ((v ushr 16) and 0xFF))
                }
            }
            else -> Unit
        }
    }

    fun compress(format: CompressFormat, quality: Int, stream: OutputStream): Boolean =
        try {
            if (format == CompressFormat.JPEG) {
                val rgb = BufferedImage(getWidth(), getHeight(), BufferedImage.TYPE_INT_RGB)
                val g = rgb.createGraphics()
                g.color = Color.WHITE
                g.fillRect(0, 0, getWidth(), getHeight())
                g.drawImage(image, 0, 0, null)
                g.dispose()
                val writer = ImageIO.getImageWritersByFormatName("jpeg").next()
                val param = writer.defaultWriteParam.apply {
                    compressionMode = ImageWriteParam.MODE_EXPLICIT
                    compressionQuality = quality.coerceIn(0, 100) / 100f
                }
                try {
                    ImageIO.createImageOutputStream(stream).use { out ->
                        writer.output = out
                        writer.write(null, IIOImage(rgb, null, null), param)
                    }
                } finally {
                    writer.dispose()
                }
                true
            } else {
                val fmt = when (format) {
                    CompressFormat.WEBP, CompressFormat.WEBP_LOSSY, CompressFormat.WEBP_LOSSLESS -> "webp"
                    else -> "png"
                }
                ImageIO.write(image, fmt, stream) || ImageIO.write(image, "png", stream)
            }
        } catch (_: IOException) {
            false
        }

    companion object {
        init {
            ImageIO.setUseCache(false)
        }

        internal fun fromBufferedImage(src: BufferedImage): Bitmap {
            if (src.type == BufferedImage.TYPE_INT_ARGB) {
                return Bitmap(src, Config.ARGB_8888)
            }
            val argb = BufferedImage(src.width, src.height, BufferedImage.TYPE_INT_ARGB)
            val g: Graphics2D = argb.createGraphics()
            g.drawImage(src, 0, 0, null)
            g.dispose()
            return Bitmap(argb, Config.ARGB_8888)
        }

        @JvmStatic
        fun createBitmap(width: Int, height: Int, config: Config?): Bitmap =
            Bitmap(
                BufferedImage(width.coerceAtLeast(1), height.coerceAtLeast(1), BufferedImage.TYPE_INT_ARGB),
                config,
            )

        @JvmStatic
        fun createBitmap(source: Bitmap, x: Int, y: Int, width: Int, height: Int): Bitmap {
            val out = createBitmap(width, height, source.config)
            val g = out.image.createGraphics()
            g.drawImage(source.image, 0, 0, width, height, x, y, x + width, y + height, null)
            g.dispose()
            return out
        }

        @JvmStatic
        fun createBitmap(source: Bitmap): Bitmap =
            createBitmap(source, 0, 0, source.getWidth(), source.getHeight())

        @JvmStatic
        fun createBitmap(colors: IntArray, width: Int, height: Int, config: Config?): Bitmap =
            createBitmap(width, height, config).also {
                it.image.setRGB(0, 0, width, height, colors, 0, width)
            }

        @JvmStatic
        fun createScaledBitmap(src: Bitmap, width: Int, height: Int, filter: Boolean): Bitmap {
            val out = createBitmap(width, height, src.config)
            val g = out.image.createGraphics()
            if (filter) {
                g.setRenderingHint(
                    RenderingHints.KEY_INTERPOLATION,
                    RenderingHints.VALUE_INTERPOLATION_BILINEAR,
                )
            }
            g.drawImage(src.image, 0, 0, width, height, null)
            g.dispose()
            return out
        }
    }
}

object BitmapFactory {
    init {
        ImageIO.setUseCache(false)
    }

    class Options {
        @JvmField var inJustDecodeBounds: Boolean = false
        @JvmField var inMutable: Boolean = false
        @JvmField var inScaled: Boolean = true
        @JvmField var inSampleSize: Int = 1
        @JvmField var inPreferredConfig: Bitmap.Config = Bitmap.Config.ARGB_8888
        @JvmField var outWidth: Int = -1
        @JvmField var outHeight: Int = -1
        @JvmField var outMimeType: String? = null
    }

    @JvmStatic
    @JvmOverloads
    fun decodeByteArray(data: ByteArray, offset: Int, length: Int, opts: Options? = null): Bitmap? =
        decodeStream(ByteArrayInputStream(data, offset, length), null, opts)

    @JvmStatic
    fun decodeStream(stream: InputStream): Bitmap? = decodeStream(stream, null, null)

    @JvmStatic
    fun decodeStream(stream: InputStream, outPadding: Rect?, opts: Options?): Bitmap? {
        return try {
            ImageIO.createImageInputStream(stream)?.use { input ->
                val readers = ImageIO.getImageReaders(input)
                if (!readers.hasNext()) return null
                val reader = readers.next()
                try {
                    reader.setInput(input, true, true)
                    if (opts != null) {
                        opts.outWidth = reader.getWidth(0)
                        opts.outHeight = reader.getHeight(0)
                        opts.outMimeType = "image/${reader.formatName.lowercase()}"
                        if (opts.inJustDecodeBounds) return null
                    }
                    val param = reader.defaultReadParam
                    val sample = (opts?.inSampleSize ?: 1).coerceAtLeast(1)
                    if (sample > 1) {
                        param.setSourceSubsampling(sample, sample, 0, 0)
                    }
                    Bitmap.fromBufferedImage(reader.read(0, param))
                } finally {
                    reader.dispose()
                }
            }
        } catch (_: Exception) {
            null
        }
    }

    @JvmStatic
    @JvmOverloads
    fun decodeFile(pathName: String, opts: Options? = null): Bitmap? =
        try {
            FileInputStream(pathName).use { decodeStream(it, null, opts) }
        } catch (_: IOException) {
            null
        }
}
