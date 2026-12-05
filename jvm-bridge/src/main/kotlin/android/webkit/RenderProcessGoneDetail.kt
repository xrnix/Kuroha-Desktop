package android.webkit

/** Minimal desktop stand-in; our WebKit process exiting is always a "crash" from the caller's view. */
open class RenderProcessGoneDetail(
	private val crashed: Boolean = true,
) {
	open fun didCrash(): Boolean = crashed
	open fun rendererPriorityAtExit(): Int = 0
}
