package android.os

import java.io.Closeable
import java.io.File
import java.io.FileNotFoundException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

open class HandlerThread @JvmOverloads constructor(
    name: String,
    priority: Int = 0,
) : Thread(name) {
    private var looper: Looper? = null
    private val lock = Object()

    init {
        isDaemon = true
    }

    override fun run() {
        Looper.prepare()
        synchronized(lock) {
            looper = Looper.myLooper()
            lock.notifyAll()
        }
        Looper.loop()
    }

    open fun getLooper(): Looper? {
        if (!isAlive) return null
        synchronized(lock) {
            while (isAlive && looper == null) {
                try {
                    lock.wait()
                } catch (_: InterruptedException) {
                }
            }
            return looper
        }
    }

    open fun quit(): Boolean = getLooper()?.also { it.quit() } != null

    open fun quitSafely(): Boolean = getLooper()?.also { it.quitSafely() } != null
}

class Message {
    @JvmField var obj: Any? = null
    @JvmField var what: Int = 0
    @JvmField var arg1: Int = 0
    @JvmField var arg2: Int = 0

    fun sendToTarget() {}
}

interface Parcelable

open class ParcelFileDescriptor private constructor(
    private val backingFile: File,
) : Closeable {
    private var fd: Int = -1

    fun file(): File = backingFile

    @Synchronized
    open fun getFd(): Int {
        if (fd < 0) {
            fd = nextFd.getAndIncrement()
            openDescriptors[fd] = this
        }
        return fd
    }

    open fun detachFd(): Int = getFd()

    @Synchronized
    override fun close() {
        if (fd >= 0) {
            openDescriptors.remove(fd)
        }
    }

    companion object {
        const val MODE_READ_ONLY = 0x10000000
        const val MODE_WRITE_ONLY = 0x20000000
        const val MODE_READ_WRITE = 0x30000000
        const val MODE_CREATE = 0x08000000
        const val MODE_TRUNCATE = 0x04000000
        const val MODE_APPEND = 0x02000000

        private val openDescriptors = ConcurrentHashMap<Int, ParcelFileDescriptor>()
        private val nextFd = AtomicInteger(1000)

        @JvmStatic
        @Throws(FileNotFoundException::class)
        fun open(file: File, mode: Int): ParcelFileDescriptor {
            if ((mode and MODE_CREATE) == 0 && (mode and MODE_WRITE_ONLY) == 0 && !file.exists()) {
                throw FileNotFoundException(file.path)
            }
            return ParcelFileDescriptor(file)
        }

        @JvmStatic
        fun fileOf(fd: Int): File? = openDescriptors[fd]?.backingFile
    }
}

open class ResultReceiver(
    private val handler: Handler?,
) : Parcelable {
    open fun send(resultCode: Int, resultData: Bundle?) {
        if (handler != null) {
            handler.post { onReceiveResult(resultCode, resultData) }
        } else {
            onReceiveResult(resultCode, resultData)
        }
    }

    protected open fun onReceiveResult(resultCode: Int, resultData: Bundle?) {}
}
