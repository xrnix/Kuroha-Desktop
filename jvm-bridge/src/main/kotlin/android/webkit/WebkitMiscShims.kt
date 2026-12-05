package android.webkit

@Retention(AnnotationRetention.RUNTIME)
@Target(AnnotationTarget.FUNCTION)
annotation class JavascriptInterface

object URLUtil {
    @JvmStatic
    fun isHttpUrl(url: String?): Boolean =
        url != null && url.regionMatches(0, "http://", 0, 7, ignoreCase = true)

    @JvmStatic
    fun isHttpsUrl(url: String?): Boolean =
        url != null && url.regionMatches(0, "https://", 0, 8, ignoreCase = true)

    @JvmStatic
    fun isNetworkUrl(url: String?): Boolean = isHttpUrl(url) || isHttpsUrl(url)

    @JvmStatic
    fun isValidUrl(url: String?): Boolean {
        if (url.isNullOrEmpty()) return false
        val lower = url.lowercase()
        return isNetworkUrl(url) ||
            lower.startsWith("file://") ||
            lower.startsWith("data:") ||
            lower.startsWith("about:") ||
            lower.startsWith("javascript:") ||
            lower.startsWith("content:")
    }

    @JvmStatic
    fun guessFileName(url: String?, contentDisposition: String?, mimeType: String?): String {
        val path = url.orEmpty().replace(Regex("[?#].*"), "")
        val name = path.substringAfterLast('/')
        return name.ifEmpty { "downloadfile" }
    }
}

fun interface ValueCallback<T> {
    fun onReceiveValue(value: T)
}
