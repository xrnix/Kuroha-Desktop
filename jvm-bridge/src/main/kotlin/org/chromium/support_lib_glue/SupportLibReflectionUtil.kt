package org.chromium.support_lib_glue

import android.webkit.WebView
import java.lang.reflect.InvocationHandler

object SupportLibReflectionUtil {
    private val CAPS = arrayOf(
        "DOCUMENT_START_SCRIPT:1",
        "WEB_MESSAGE_LISTENER",
        "WEB_MESSAGE_ARRAY_BUFFER",
    )

    @JvmStatic
    fun createWebViewProviderFactory(): InvocationHandler =
        InvocationHandler { proxy, method, args ->
            when (method.name) {
                "getSupportedFeatures" -> CAPS.copyOf()
                "createWebView" -> webViewHandler(args!![0] as WebView)
                else -> defaultDispatch(proxy, method.name, args)
            }
        }

    private fun webViewHandler(view: WebView): InvocationHandler =
        InvocationHandler { proxy, method, args ->
            when (method.name) {
                "addDocumentStartJavaScript" -> {
                    @Suppress("UNCHECKED_CAST")
                    view.addDocumentStartScript(
                        args!![0] as String,
                        (args[1] as Array<String>).toList(),
                    )
                    InvocationHandler { p, m, a ->
                        if (m.name == "remove") null else defaultDispatch(p, m.name, a)
                    }
                }
                "addWebMessageListener" -> {
                    @Suppress("UNCHECKED_CAST")
                    view.addMessageListener(
                        args!![0] as String,
                        (args[1] as Array<String>).toList(),
                        args[2] as InvocationHandler,
                    )
                    null
                }
                "removeWebMessageListener" -> {
                    view.listeners.remove(args!![0] as String)
                    null
                }
                "setAudioMuted" -> null
                else -> defaultDispatch(proxy, method.name, args)
            }
        }

    private fun defaultDispatch(proxy: Any?, op: String, args: Array<out Any?>?): Any? =
        when (op) {
            "equals" -> proxy === args?.getOrNull(0)
            "hashCode" -> System.identityHashCode(proxy)
            "toString" -> "KurohaWebViewGlue"
            else -> throw UnsupportedOperationException("Unsupported support-lib call: $op")
        }
}
