package android.webkit

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.view.MotionEvent
import android.view.ViewGroup
import io.kuroha.bridge.WebViewBridge
import kotlinx.serialization.json.put
import java.lang.reflect.InvocationHandler
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

open class WebView(context: Context?) : ViewGroup(context) {
    internal val id: Int = WebViewBridge.register(this)
    private val webSettings = WebSettings()
    private var viewClient: WebViewClient = WebViewClient()
    private var chromeClient: WebChromeClient? = null
    internal val interfaces = ConcurrentHashMap<String, Any>()
    internal val listeners = ConcurrentHashMap<String, Pair<List<String>, InvocationHandler>>()
    private val scriptCounter = AtomicInteger(1)
    @Volatile
    internal var destroyed = false
    @Volatile
    private var currentUrl: String? = null
    private var lastSyncedConfig: String? = null

    init {
        emitBounds("create")
    }

    open fun getSettings(): WebSettings = webSettings
    open fun setWebViewClient(client: WebViewClient) {
        viewClient = client
    }
    open fun getWebViewClient(): WebViewClient = viewClient
    open fun setWebChromeClient(client: WebChromeClient?) {
        chromeClient = client
    }
    open fun getWebChromeClient(): WebChromeClient? = chromeClient
    open fun getUrl(): String? = currentUrl
    open fun getOriginalUrl(): String? = currentUrl
    open fun getTitle(): String? = null
    open fun getProgress(): Int = 100

    private fun emitBounds(op: String) {
        WebViewBridge.send(op, id) {
            put("width", WebViewBridge.cssWidth(this@WebView))
            put("height", WebViewBridge.cssHeight(this@WebView))
        }
    }

    private fun pushSettingsIfChanged() {
        val ua = webSettings.getUserAgentString()
        val loadImages = !webSettings.imagesBlocked()
        val fingerprint = "$ua|$loadImages"
        if (fingerprint == lastSyncedConfig) return
        lastSyncedConfig = fingerprint
        WebViewBridge.send("settings", id) {
            put("userAgent", ua)
            put("images", loadImages)
        }
    }

    open fun loadUrl(url: String) = loadUrl(url, emptyMap())

    open fun loadUrl(url: String, additionalHttpHeaders: Map<String, String>) {
        if (destroyed) return
        pushSettingsIfChanged()
        currentUrl = url
        WebViewBridge.send("load", id) {
            put("url", url)
            put("headers", WebViewBridge.json(additionalHttpHeaders))
        }
    }

    open fun loadData(data: String, mimeType: String?, encoding: String?) =
        loadDataWithBaseURL("about:blank", data, mimeType, encoding, null)

    open fun loadDataWithBaseURL(
        baseUrl: String?,
        data: String,
        mimeType: String?,
        encoding: String?,
        historyUrl: String?,
    ) {
        if (destroyed) return
        pushSettingsIfChanged()
        currentUrl = baseUrl
        WebViewBridge.send("loadHtml", id) {
            put("baseUrl", baseUrl ?: "about:blank")
            put("html", data)
        }
    }

    open fun reload() {
        currentUrl?.let { loadUrl(it) }
    }

    open fun stopLoading() {
        if (!destroyed) WebViewBridge.send("stop", id) {}
    }

    open fun canGoBack(): Boolean = false
    open fun goBack() {}
    open fun clearCache(includeDiskFiles: Boolean) {}
    open fun clearHistory() {}
    open fun clearFormData() {}
    open fun onPause() {}
    open fun onResume() {}
    open fun pauseTimers() {}
    open fun resumeTimers() {}

    open fun evaluateJavascript(script: String, resultCallback: ValueCallback<String>?) {
        if (destroyed) return
        val callbackId = resultCallback?.let { WebViewBridge.callback(it) }
        WebViewBridge.send("eval", id) {
            put("script", script)
            if (callbackId != null) put("cb", callbackId)
        }
    }

    open fun addJavascriptInterface(obj: Any, name: String) {
        interfaces[name] = obj
        WebViewBridge.send("addInterface", id) { put("name", name) }
    }

    open fun removeJavascriptInterface(name: String) {
        interfaces.remove(name)
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (destroyed) return false
        val scale = getResources().displayMetrics.density
        WebViewBridge.send("touch", id) {
            put("action", event.getActionMasked())
            put("x", event.getX() / scale)
            put("y", event.getY() / scale)
        }
        return true
    }

    open fun postVisualStateCallback(requestId: Long, callback: VisualStateCallback) {
        Handler(Looper.getMainLooper()).postDelayed(
            { if (!destroyed) callback.onComplete(requestId) },
            32,
        )
    }

    override fun onSizeChanged(width: Int, height: Int) {
        if (destroyed || width <= 0 || height <= 0) return
        emitBounds("resize")
    }

    open fun destroy() {
        if (destroyed) return
        destroyed = true
        WebViewBridge.send("destroy", id) {}
        WebViewBridge.detachTarget(this)
    }

    internal fun addDocumentStartScript(script: String, rules: List<String>): Int {
        val token = scriptCounter.getAndIncrement()
        WebViewBridge.send("addScript", id) {
            put("script", script)
            put("rules", WebViewBridge.json(rules))
        }
        return token
    }

    internal fun addMessageListener(name: String, rules: List<String>, handler: InvocationHandler) {
        listeners[name] = rules to handler
        WebViewBridge.send("addListener", id) { put("name", name) }
    }

    internal fun onPageStarted(url: String) {
        currentUrl = url
        viewClient.onPageStarted(this, url, null)
    }

    internal fun onPageFinished(url: String) {
        currentUrl = url
        viewClient.onPageFinished(this, url)
    }

    internal fun onConsole(message: ConsoleMessage) {
        if (chromeClient?.onConsoleMessage(message) != true) {
            android.util.Log.d("WebView", message.message())
        }
    }

    abstract class VisualStateCallback {
        abstract fun onComplete(requestId: Long)
    }

    companion object {
        @JvmStatic
        fun getWebViewClassLoader(): ClassLoader = WebView::class.java.classLoader

        @JvmStatic
        fun setWebContentsDebuggingEnabled(enabled: Boolean) {}

        @JvmStatic
        fun setDataDirectorySuffix(suffix: String) {}

        @JvmStatic
        fun getCurrentWebViewPackage(): Any? = null
    }
}
