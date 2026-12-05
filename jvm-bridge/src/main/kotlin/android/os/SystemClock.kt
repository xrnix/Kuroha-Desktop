package android.os

/** Monotonic clock shim used by the rate-limit interceptors. */
object SystemClock {

	@JvmStatic
	fun elapsedRealtime(): Long = System.nanoTime() / 1_000_000L

	@JvmStatic
	fun elapsedRealtimeNanos(): Long = System.nanoTime()

	@JvmStatic
	fun uptimeMillis(): Long = System.nanoTime() / 1_000_000L

	@JvmStatic
	fun currentThreadTimeMillis(): Long = System.nanoTime() / 1_000_000L

	@JvmStatic
	fun sleep(ms: Long) {
		Thread.sleep(ms)
	}
}
