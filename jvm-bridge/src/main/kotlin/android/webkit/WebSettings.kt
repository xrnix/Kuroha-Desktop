package android.webkit

import android.content.Context

open class WebSettings {
    private var userAgent: String = ENGINE_UA
    private var jsEnabled: Boolean = false
    private var domStorageEnabled: Boolean = false
    private var blockNetworkImage: Boolean = false
    private var wideViewPort: Boolean = false
    private var loadWithOverviewMode: Boolean = false
    private var supportMultipleWindows: Boolean = false
    private var loadsImagesAutomatically: Boolean = true
    private var cacheMode: Int = LOAD_DEFAULT

    @Synchronized
    fun getUserAgentString(): String = userAgent

    @Synchronized
    fun setUserAgentString(ua: String?) {
        userAgent = if (ua.isNullOrEmpty()) ENGINE_UA else ua
    }

    @Synchronized
    fun getJavaScriptEnabled(): Boolean = jsEnabled

    @Synchronized
    fun setJavaScriptEnabled(enabled: Boolean) {
        jsEnabled = enabled
    }

    @Synchronized
    fun getDomStorageEnabled(): Boolean = domStorageEnabled

    @Synchronized
    fun setDomStorageEnabled(enabled: Boolean) {
        domStorageEnabled = enabled
    }

    @Synchronized
    fun getBlockNetworkImage(): Boolean = blockNetworkImage

    @Synchronized
    fun setBlockNetworkImage(flag: Boolean) {
        blockNetworkImage = flag
    }

    @Synchronized
    fun getLoadsImagesAutomatically(): Boolean = loadsImagesAutomatically

    @Synchronized
    fun setLoadsImagesAutomatically(flag: Boolean) {
        loadsImagesAutomatically = flag
    }

    @Synchronized
    fun getUseWideViewPort(): Boolean = wideViewPort

    @Synchronized
    fun setUseWideViewPort(use: Boolean) {
        wideViewPort = use
    }

    @Synchronized
    fun getLoadWithOverviewMode(): Boolean = loadWithOverviewMode

    @Synchronized
    fun setLoadWithOverviewMode(overview: Boolean) {
        loadWithOverviewMode = overview
    }

    @Synchronized
    fun setSupportMultipleWindows(support: Boolean) {
        supportMultipleWindows = support
    }

    @Synchronized
    fun supportMultipleWindows(): Boolean = supportMultipleWindows

    @Synchronized
    fun getCacheMode(): Int = cacheMode

    @Synchronized
    fun setCacheMode(mode: Int) {
        cacheMode = mode
    }

    fun setDatabaseEnabled(enabled: Boolean) {}
    fun setMixedContentMode(mode: Int) {}
    fun setMediaPlaybackRequiresUserGesture(require: Boolean) {}
    fun setJavaScriptCanOpenWindowsAutomatically(flag: Boolean) {}
    fun setAllowFileAccess(allow: Boolean) {}
    fun setAllowContentAccess(allow: Boolean) {}
    fun setBuiltInZoomControls(enabled: Boolean) {}
    fun setDisplayZoomControls(enabled: Boolean) {}
    fun setSupportZoom(support: Boolean) {}
    fun setTextZoom(textZoom: Int) {}
    fun setGeolocationEnabled(flag: Boolean) {}
    fun setOffscreenPreRaster(enabled: Boolean) {}

    @Synchronized
    internal fun imagesBlocked(): Boolean = blockNetworkImage || !loadsImagesAutomatically

    companion object {
        const val LOAD_DEFAULT = -1
        const val LOAD_NO_CACHE = 2
        const val MIXED_CONTENT_ALWAYS_ALLOW = 0
        const val MIXED_CONTENT_COMPATIBILITY_MODE = 2

        internal const val DEFAULT_UA =
            "Mozilla/5.0 (Linux; Android 16; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Mobile Safari/537.36"
        internal const val ENGINE_UA =
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/27.2 Safari/605.1.15"

        @JvmStatic
        fun getDefaultUserAgent(context: Context?): String = DEFAULT_UA
    }
}
