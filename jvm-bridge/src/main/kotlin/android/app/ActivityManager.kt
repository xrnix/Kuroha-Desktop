package android.app

open class ActivityManager {
    open fun getMemoryInfo(outInfo: MemoryInfo) {
        outInfo.totalMem = 8L shl 30
        outInfo.availMem = 4L shl 30
        outInfo.threshold = 256L shl 20
        outInfo.lowMemory = false
    }

    open fun isLowRamDevice(): Boolean = false

    open fun getMemoryClass(): Int = 512

    class MemoryInfo {
        @JvmField var availMem: Long = 0L
        @JvmField var totalMem: Long = 0L
        @JvmField var threshold: Long = 0L
        @JvmField var lowMemory: Boolean = false
    }
}
