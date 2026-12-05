package android.webkit

/** Minimal desktop stand-in for the error passed to [WebViewClient.onReceivedError]. */
open class WebResourceError(
	private val code: Int = 0,
	private val descriptionText: String? = null,
) {
	open fun getErrorCode(): Int = code

	open fun getDescription(): String? = descriptionText
}
