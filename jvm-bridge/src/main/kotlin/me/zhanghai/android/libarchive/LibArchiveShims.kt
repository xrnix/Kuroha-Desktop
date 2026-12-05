package me.zhanghai.android.libarchive

import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.charset.StandardCharsets
import java.util.Enumeration
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import java.util.zip.ZipEntry
import java.util.zip.ZipException
import java.util.zip.ZipFile

object Archive {
    internal val handles = ConcurrentHashMap<Long, Any>()
    private val nextHandle = AtomicLong(1L)

    private class ZipReader {
        var zip: ZipFile? = null
        var entries: Enumeration<out ZipEntry>? = null
        var current: ZipEntry? = null
        var currentHandle: Long = 0L
    }

    private fun allocateHandle(obj: Any): Long {
        val id = nextHandle.getAndIncrement()
        handles[id] = obj
        return id
    }

    private fun requireReader(archive: Long): ZipReader =
        handles[archive] as? ZipReader ?: throw IllegalStateException("no archive $archive")

    @JvmStatic
    fun readNew(): Long = allocateHandle(ZipReader())

    @JvmStatic
    fun readSupportFilterAll(archive: Long) {}

    @JvmStatic
    fun readSupportFormatAll(archive: Long) {}

    @JvmStatic
    fun setCharset(archive: Long, charset: ByteArray?) {}

    @JvmStatic
    @Throws(IOException::class)
    fun readOpenFileName(archive: Long, fileName: ByteArray, blockSize: Long) {
        var len = fileName.size
        while (len > 0 && fileName[len - 1] == 0.toByte()) {
            len--
        }
        val reader = requireReader(archive)
        val path = String(fileName, 0, len, StandardCharsets.UTF_8)
        reader.zip = try {
            ZipFile(File(path))
        } catch (err: ZipException) {
            throw IOException("Only ZIP and CBZ archives open in Kuroha", err)
        }
        reader.entries = reader.zip?.entries()
    }

    @JvmStatic
    fun readNextHeader(archive: Long): Long {
        val reader = requireReader(archive)
        if (reader.currentHandle != 0L) {
            handles.remove(reader.currentHandle)
        }
        val entries = reader.entries
        if (entries == null || !entries.hasMoreElements()) {
            reader.current = null
            reader.currentHandle = 0L
            return 0L
        }
        val next = entries.nextElement()
        reader.current = next
        reader.currentHandle = allocateHandle(next)
        return reader.currentHandle
    }

    @JvmStatic
    @Throws(IOException::class)
    fun readDataIntoFd(archive: Long, fd: Int) {
        val reader = requireReader(archive)
        val outFile = ParcelFileDescriptor.fileOf(fd)
        val entry = reader.current
        val zip = reader.zip
        if (outFile == null || entry == null || zip == null) {
            throw IOException("nothing to write to descriptor $fd")
        }
        zip.getInputStream(entry).use { input ->
            FileOutputStream(outFile).use { output ->
                input.transferTo(output)
            }
        }
    }

    @JvmStatic
    fun readFree(archive: Long) {
        val reader = handles.remove(archive) as? ZipReader ?: return
        if (reader.currentHandle != 0L) {
            handles.remove(reader.currentHandle)
        }
        runCatching { reader.zip?.close() }
    }
}

object ArchiveEntry {
    const val AE_IFMT = 0xF000
    const val AE_IFREG = 0x8000
    const val AE_IFDIR = 0x4000

    private fun requireEntry(handle: Long): ZipEntry =
        Archive.handles[handle] as? ZipEntry ?: throw IllegalStateException("no entry $handle")

    @JvmStatic
    fun pathnameUtf8(entry: Long): String = requireEntry(entry).name

    @JvmStatic
    fun pathname(entry: Long): ByteArray = requireEntry(entry).name.toByteArray(StandardCharsets.UTF_8)

    @JvmStatic
    fun filetype(entry: Long): Int = if (requireEntry(entry).isDirectory) AE_IFDIR else AE_IFREG

    @JvmStatic
    fun size(entry: Long): Long = requireEntry(entry).size
}
