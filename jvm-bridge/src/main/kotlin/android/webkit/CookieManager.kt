package android.webkit

import eu.kanade.tachiyomi.network.NetworkHelper
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import uy.kohesive.injekt.Injekt
import uy.kohesive.injekt.api.get

open class CookieManager private constructor() {
    private val store
        get() = Injekt.get<NetworkHelper>().cookieJar

    @Synchronized
    open fun setCookie(url: String?, value: String?) {
        val target = url?.toHttpUrlOrNull() ?: return
        if (value == null) return
        store.add(target, listOf(value))
    }

    @Synchronized
    open fun setCookie(url: String?, value: String?, callback: ValueCallback<Boolean>?) {
        setCookie(url, value)
        callback?.onReceiveValue(true)
    }

    @Synchronized
    open fun getCookie(url: String?): String? {
        val target = url?.toHttpUrlOrNull() ?: return null
        val list = store.loadForRequest(target)
        return if (list.isEmpty()) null else list.joinToString("; ") { "${it.name}=${it.value}" }
    }

    @Synchronized
    open fun getCookies(url: String?): Map<String, String> {
        val target = url?.toHttpUrlOrNull() ?: return emptyMap()
        return store.loadForRequest(target).associate { it.name to it.value }
    }

    @Synchronized
    open fun removeAllCookies(callback: ValueCallback<Boolean>?) {
        callback?.onReceiveValue(true)
    }

    @Synchronized
    open fun removeSessionCookies(callback: ValueCallback<Boolean>?) {
        callback?.onReceiveValue(true)
    }

    open fun flush() = Unit
    open fun setAcceptCookie(accept: Boolean) = Unit
    open fun acceptCookie(): Boolean = true
    open fun setAcceptThirdPartyCookies(webView: WebView?, accept: Boolean) = Unit
    open fun acceptThirdPartyCookies(webView: WebView?): Boolean = true
    open fun hasCookies(): Boolean = true

    companion object {
        private val singleton = CookieManager()

        @JvmStatic
        fun getInstance(): CookieManager = singleton
    }
}
