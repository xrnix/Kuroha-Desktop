package io.kuroha.bridge

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.text.Html
import android.text.Layout
import android.text.StaticLayout
import android.text.TextPaint
import app.cash.quickjs.QuickJs
import app.cash.quickjs.QuickJsException
import me.zhanghai.android.libarchive.Archive
import me.zhanghai.android.libarchive.ArchiveEntry
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.nio.IntBuffer
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.util.Base64
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class HostRuntimeSpec {
    private fun encodePng(bmp: Bitmap): ByteArray {
        val out = ByteArrayOutputStream()
        assertTrue(bmp.compress(Bitmap.CompressFormat.PNG, 100, out))
        return out.toByteArray()
    }

    @Test
    fun `bitmap tile unscrambling and jpeg roundtrip`() {
        val page = Bitmap.createBitmap(4, 2, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(page)
        canvas.drawColor(0xFFFF0000.toInt())
        val bluePaint = Paint().apply { setColor(0xFF0000FF.toInt()) }
        canvas.drawRect(2f, 0f, 4f, 2f, bluePaint)

        val pngBytes = encodePng(page)
        val decoded = BitmapFactory.decodeByteArray(pngBytes, 0, pngBytes.size)!!
        assertEquals(4, decoded.getWidth())

        val swapped = Bitmap.createBitmap(4, 2, Bitmap.Config.ARGB_8888)
        Canvas(swapped).apply {
            drawBitmap(decoded, Rect(0, 0, 2, 2), Rect(2, 0, 4, 2), null)
            drawBitmap(decoded, Rect(2, 0, 4, 2), Rect(0, 0, 2, 2), null)
        }
        assertEquals(0xFF0000FF.toInt(), swapped.getPixel(0, 0))
        assertEquals(0xFFFF0000.toInt(), swapped.getPixel(3, 1))

        val jpegOut = ByteArrayOutputStream()
        assertTrue(swapped.compress(Bitmap.CompressFormat.JPEG, 90, jpegOut))
        val jpegBytes = jpegOut.toByteArray()
        assertEquals(2, BitmapFactory.decodeByteArray(jpegBytes, 0, jpegBytes.size)!!.getHeight())
        assertNull(BitmapFactory.decodeByteArray(byteArrayOf(1, 2, 3), 0, 3))
    }

    @Test
    fun `webp plugin decodes valid image`() {
        val webp = Base64.getDecoder().decode("UklGRiIAAABXRUJQVlA4IBYAAAAwAQCdASoBAAEADsD+JaQAA3AAAAAA")
        val bmp = BitmapFactory.decodeByteArray(webp, 0, webp.size)
        assertNotNull(bmp)
        assertEquals(1, bmp!!.getWidth())
    }

    @Test
    fun `rgba byte and int buffers roundtrip`() {
        val bmp = Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888)
        val raw = byteArrayOf(
            0x11, 0x22, 0x33, 0xFF.toByte(),
            0x44, 0x55, 0x66, 0x80.toByte(),
            0x77, 0x88.toByte(), 0x99.toByte(), 0x10,
            0x01, 0x02, 0x03, 0x00,
        )
        bmp.copyPixelsFromBuffer(ByteBuffer.wrap(raw))
        assertEquals(0xFF112233.toInt(), bmp.getPixel(0, 0))
        assertEquals(0x80445566.toInt(), bmp.getPixel(1, 0))
        assertEquals(0x10778899, bmp.getPixel(0, 1))
        assertEquals(0x00010203, bmp.getPixel(1, 1))

        val backBytes = ByteBuffer.allocate(raw.size)
        bmp.copyPixelsToBuffer(backBytes)
        assertArrayEquals(raw, backBytes.array())

        val ints = IntArray(4)
        bmp.copyPixelsToBuffer(IntBuffer.wrap(ints))
        val copy = Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888)
        copy.copyPixelsFromBuffer(IntBuffer.wrap(ints))
        val back2 = ByteBuffer.allocate(raw.size)
        copy.copyPixelsToBuffer(back2)
        assertArrayEquals(raw, back2.array())
    }

    @Test
    fun `static layout wraps and renders dark glyphs`() {
        val paint = TextPaint().apply {
            setTextSize(20f)
            setColor(0xFF000000.toInt())
        }
        val text = "The quick brown fox jumps over the lazy dog\nagain"
        val layout = StaticLayout.Builder.obtain(text, 0, text.length, paint, 120)
            .setAlignment(Layout.Alignment.ALIGN_CENTER)
            .build()
        assertTrue(layout.getLineCount() > 2)

        val bmp = Bitmap.createBitmap(120, layout.getHeight() + 4, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bmp)
        canvas.drawColor(0xFFFFFFFF.toInt())
        layout.draw(canvas)

        var darkPixels = 0
        for (y in 0 until bmp.getHeight()) {
            for (x in 0 until bmp.getWidth()) {
                if ((bmp.getPixel(x, y) and 0xFF) < 128) darkPixels++
            }
        }
        assertTrue(darkPixels > 50)
    }

    @Test
    fun `quickjs actor evaluates modern js and bytecode`() {
        QuickJs.create().use { js ->
            assertEquals(2, js.evaluate("1 + 1"))
            assertEquals(2.5, js.evaluate("(() => 2.5)()"))
            assertEquals("ab", js.evaluate("let a = 'a'; a + `b`"))
            assertArrayEquals(arrayOf<Any>(1, "x"), js.evaluate("[1, 'x']") as Array<*>)
            assertEquals("{\"k\":[1]}", js.evaluate("JSON.stringify({k: [1]})"))
            assertNull(js.evaluate("undefined"))
            assertEquals(42, js.execute(js.compile("6 * 7", "x.js")))
            assertThrows(QuickJsException::class.java) { js.evaluate("nope(") }
            assertEquals("ok", js.evaluate("({ m(a, b = 1) { return a } })?.m('o') + 'k'"))
            assertEquals(3, js.evaluate("({ async f(x = 2) { return x } }).f instanceof Function ? 3 : 0"))
        }
    }

    @Test
    fun `html preserves paragraph and break newlines`() {
        assertEquals("a\nb\nc", Html.fromHtml("<p>a</p><p>b<br>c</p>", Html.FROM_HTML_MODE_LEGACY).toString())
    }

    @Test
    fun `uri builder percent encodes path and query`() {
        val uri = Uri.parse("https://x.com/a?q=1")
            .buildUpon()
            .appendPath("b c")
            .appendQueryParameter("k", "v w")
            .build()
        assertEquals("https://x.com/a/b%20c?q=1&k=v%20w", uri.toString())
    }

    @Test
    fun `libarchive shim extracts cbz entries`() {
        val tempDir = Files.createTempDirectory("arc").toFile()
        val cbz = File(tempDir, "a.cbz")
        val page = File(tempDir, "p1")
        ZipOutputStream(FileOutputStream(cbz)).use { zos ->
            zos.putNextEntry(ZipEntry("001.jpg"))
            zos.write("page".toByteArray(StandardCharsets.UTF_8))
        }

        val archive = Archive.readNew()
        Archive.readSupportFormatAll(archive)
        Archive.readOpenFileName(archive, (cbz.path + "\u0000").toByteArray(StandardCharsets.UTF_8), 10240)
        val entry = Archive.readNextHeader(archive)
        assertEquals("001.jpg", ArchiveEntry.pathnameUtf8(entry))
        assertEquals(ArchiveEntry.AE_IFREG, ArchiveEntry.filetype(entry))

        ParcelFileDescriptor.open(
            page,
            ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_CREATE,
        ).use { fd ->
            Archive.readDataIntoFd(archive, fd.getFd())
        }
        assertEquals("page", Files.readString(page.toPath()))
        assertEquals(0L, Archive.readNextHeader(archive))
        Archive.readFree(archive)
    }
}
