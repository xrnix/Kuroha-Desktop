package android.os

import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

/**
 * Minimal desktop stand-in for Android's `Handler`. Extensions use it almost exclusively to hop
 * onto a looper or delay a callback; nothing here owns UI state, so a daemon executor is enough.
 */
class Handler() {

	constructor(looper: Looper?) : this()

	constructor(callback: Any?) : this()

	fun post(runnable: Runnable): Boolean {
		scheduler.execute(runnable)
		return true
	}

	fun postDelayed(runnable: Runnable, delayMillis: Long): Boolean {
		scheduler.schedule(runnable, delayMillis.coerceAtLeast(0), TimeUnit.MILLISECONDS)
		return true
	}

	fun removeCallbacks(runnable: Runnable): Unit = Unit

	fun removeCallbacksAndMessages(token: Any?): Unit = Unit

	companion object {
		private val scheduler = Executors.newScheduledThreadPool(2) { runnable ->
			Thread(runnable, "android-handler").apply { isDaemon = true }
		}
	}
}

/** Placeholder for `Looper.getMainLooper()`; desktop callbacks never need a real looper. */
class Looper {
	val isCurrentThread: Boolean get() = false

	companion object {
		@JvmField
		val mainLooper: Looper = Looper()

		@JvmStatic
		fun getMainLooper(): Looper = mainLooper

		@JvmStatic
		fun myLooper(): Looper = mainLooper

		@JvmStatic
		fun prepare(): Unit = Unit

		@JvmStatic
		fun loop(): Unit = Unit
	}

	fun quit(): Unit = Unit

	fun quitSafely(): Unit = Unit
}
