package io.kuroha.bridge

import android.app.Dialog
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.webkit.ConsoleMessage
import android.webkit.JavascriptInterface
import android.webkit.RenderProcessGoneDetail
import android.webkit.ValueCallback
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.io.PrintStream
import java.lang.reflect.InvocationHandler
import java.lang.reflect.Method
import java.util.Base64
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

object IpcTransport {
    lateinit var out: PrintStream
    private val writeLock = Any()

    fun send(line: String) {
        synchronized(writeLock) {
            out.println(line)
        }
    }
}

object WebViewBridge {
    private val activeViews = ConcurrentHashMap<Int, WebView>()
    private val viewIdGen = AtomicInteger(1)
    private val evalCallbacks = ConcurrentHashMap<Long, ValueCallback<String>>()
    private val callbackIdGen = AtomicLong(1)
    private val mainHandler by lazy { Handler(Looper.getMainLooper()) }
    private val bridgePool = Executors.newCachedThreadPool { task ->
        Thread(task, "kuroha-js-bridge").apply { isDaemon = true }
    }
    private val presentedDialogs = ConcurrentHashMap<Int, Dialog>()

    private interface MessageProxyTarget {
        fun onPostMessage(
            view: WebView,
            message: InvocationHandler,
            sourceOrigin: Uri,
            isMainFrame: Boolean,
            replyProxy: InvocationHandler,
        )
    }

    private val postMessageMethod: Method =
        MessageProxyTarget::class.java.methods.first { it.name == "onPostMessage" }

    fun register(view: WebView): Int {
        val id = viewIdGen.getAndIncrement()
        activeViews[id] = view
        return id
    }

    fun detachTarget(view: WebView) {
        activeViews.remove(view.id)
    }

    fun callback(cb: ValueCallback<String>): Long {
        val id = callbackIdGen.getAndIncrement()
        evalCallbacks[id] = cb
        return id
    }

    fun present(view: WebView, dialog: Dialog) {
        presentedDialogs[view.id] = dialog
        send("present", view.id) {}
    }

    fun closedByUser(dialog: Dialog) {
        val id = presentedDialogs.entries.firstOrNull { it.value === dialog }?.key ?: return
        presentedDialogs.remove(id)
        send("unpresent", id) {}
    }

    fun cookieJarSynced(url: String, setCookies: List<String>) {
        if (activeViews.isEmpty() || setCookies.isEmpty()) return
        send("cookies", 0) {
            put("url", url)
            put("cookies", json(setCookies))
        }
    }

    fun cssWidth(view: WebView): Int =
        toCssPixels(view.getWidth(), view.getResources().displayMetrics.widthPixels, view)

    fun cssHeight(view: WebView): Int =
        toCssPixels(view.getHeight(), view.getResources().displayMetrics.heightPixels, view)

    private fun toCssPixels(px: Int, fallback: Int, view: WebView): Int {
        val raw = if (px > 0) px else fallback
        return (raw / view.getResources().displayMetrics.density).toInt()
    }

    fun json(map: Map<String, String>): JsonObject = JsonObject(map.mapValues { JsonPrimitive(it.value) })
    fun json(list: List<String>): JsonArray = JsonArray(list.map(::JsonPrimitive))

    fun send(op: String, view: Int, fields: JsonObjectBuilder.() -> Unit) {
        val payload = buildJsonObject {
            put("wv", op)
            put("view", view)
            fields()
        }
        IpcTransport.send(payload.toString())
    }

    fun onEvent(msg: JsonObject) {
        val viewId = msg["view"]?.jsonPrimitive?.intOrNull ?: -1
        val view = activeViews[viewId]
        fun str(key: String): String = msg[key]?.jsonPrimitive?.contentOrNull.orEmpty()

        when (str("wvEvent")) {
            "eval" -> {
                val cbId = msg["cb"]?.jsonPrimitive?.content?.toLongOrNull() ?: return
                val cb = evalCallbacks.remove(cbId) ?: return
                val value = str("value").ifEmpty { "null" }
                mainHandler.post { cb.onReceiveValue(value) }
            }
            "pageStarted" -> view?.let { v ->
                val url = str("url")
                mainHandler.post { if (!v.destroyed) v.onPageStarted(url) }
            }
            "pageFinished" -> view?.let { v ->
                val url = str("url")
                mainHandler.post { if (!v.destroyed) v.onPageFinished(url) }
            }
            "console" -> view?.let { v ->
                val levelName = str("level").uppercase()
                val level = runCatching { ConsoleMessage.MessageLevel.valueOf(levelName) }
                    .getOrDefault(ConsoleMessage.MessageLevel.LOG)
                val line = msg["line"]?.jsonPrimitive?.intOrNull ?: 0
                val consoleMsg = ConsoleMessage(str("message"), str("source"), line, level)
                mainHandler.post { v.onConsole(consoleMsg) }
            }
            "request" -> view?.let { v ->
                val url = str("url")
                val method = str("method").ifEmpty { "GET" }
                val isPrimaryFrame = msg["main"]?.jsonPrimitive?.booleanOrNull ?: false
                val reqId = msg["id"]?.jsonPrimitive?.content
                bridgePool.execute { handleInterceptedRequest(v, url, method, isPrimaryFrame, reqId) }
            }
            "call" -> view?.let { v ->
                val iface = str("name")
                val method = str("method")
                val args = msg["args"]?.jsonArray.orEmpty()
                bridgePool.execute { invokeJsInterface(v, iface, method, args) }
            }
            "message" -> view?.let { v ->
                val name = str("name")
                val data = str("data")
                val origin = str("origin")
                val isPrimaryFrame = msg["main"]?.jsonPrimitive?.booleanOrNull ?: true
                mainHandler.post { dispatchWebMessage(v, name, data, origin, isPrimaryFrame) }
            }
            "presentClosed" -> presentedDialogs[viewId]?.let { dialog ->
                mainHandler.post { dialog.cancel() }
            }
            "gone" -> view?.let { v ->
                val crashed = msg["crashed"]?.jsonPrimitive?.booleanOrNull ?: true
                mainHandler.post {
                    if (v.destroyed) return@post
                    v.getWebViewClient().onRenderProcessGone(
                        v,
                        object : RenderProcessGoneDetail() {
                            override fun didCrash(): Boolean = crashed
                            override fun rendererPriorityAtExit(): Int = 0
                        },
                    )
                }
            }
        }
    }

    private fun handleInterceptedRequest(
        view: WebView,
        url: String,
        method: String,
        isMainFrame: Boolean,
        requestId: String?,
    ) {
        if (view.destroyed) return
        val request = object : WebResourceRequest {
            override fun getUrl(): Uri = Uri.parse(url)
            override fun isForMainFrame(): Boolean = isMainFrame
            override fun isRedirect(): Boolean = false
            override fun hasGesture(): Boolean = false
            override fun getMethod(): String = method
            override fun getRequestHeaders(): Map<String, String> = emptyMap()
        }
        val response = runCatching { view.getWebViewClient().shouldInterceptRequest(view, request) }
            .onFailure { System.err.println("shouldInterceptRequest: $it") }
            .getOrNull()

        if (requestId == null || view.destroyed) return
        val script = "(function deliver(w){try{w.__kurohaIntercepted&&w.__kurohaIntercepted(${JsonPrimitive(requestId)},${encodeResponse(response)});}catch(e){}" +
            "try{for(let i=0;i<w.frames.length;i++)deliver(w.frames[i]);}catch(e){}})(window)"
        send("eval", view.id) { put("script", script) }
    }

    private fun encodeResponse(resp: WebResourceResponse?): String {
        if (resp == null) return "null"
        val stream = resp.data ?: return """{"error":true}"""
        val bytes = runCatching { stream.use { it.readBytes() } }.getOrDefault(ByteArray(0))
        val headers = (resp.responseHeaders ?: emptyMap()) +
            listOfNotNull(resp.mimeType?.let { "Content-Type" to it }).toMap()
        return buildJsonObject {
            put("status", resp.statusCode)
            put("reason", resp.reasonPhrase ?: "OK")
            put("headers", json(headers))
            put("body", Base64.getEncoder().encodeToString(bytes))
        }.toString()
    }

    private fun invokeJsInterface(view: WebView, iface: String, method: String, args: List<JsonElement>) {
        val target = view.interfaces[iface] ?: return
        val targetMethod = target.javaClass.methods.firstOrNull {
            it.name == method && it.parameterCount == args.size && it.isAnnotationPresent(JavascriptInterface::class.java)
        } ?: return

        runCatching {
            targetMethod.isAccessible = true
            val converted = targetMethod.parameterTypes.zip(args) { type, arg -> coerceArg(type, arg) }.toTypedArray()
            targetMethod.invoke(target, *converted)
        }.onFailure { err ->
            System.err.println("JavaScript interface $iface.$method failed: $err")
        }
    }

    private fun coerceArg(type: Class<*>, arg: JsonElement): Any? {
        val prim = arg as? JsonPrimitive
        return when (type) {
            String::class.java -> prim?.contentOrNull ?: arg.toString()
            Int::class.javaPrimitiveType, Int::class.javaObjectType -> prim?.content?.toDoubleOrNull()?.toInt() ?: 0
            Long::class.javaPrimitiveType, Long::class.javaObjectType -> prim?.content?.toDoubleOrNull()?.toLong() ?: 0L
            Double::class.javaPrimitiveType, Double::class.javaObjectType -> prim?.content?.toDoubleOrNull() ?: 0.0
            Float::class.javaPrimitiveType, Float::class.javaObjectType -> prim?.content?.toFloatOrNull() ?: 0f
            Boolean::class.javaPrimitiveType, Boolean::class.javaObjectType -> prim?.booleanOrNull ?: false
            else -> null
        }
    }

    private fun dispatchWebMessage(
        view: WebView,
        name: String,
        data: String,
        origin: String,
        isMainFrame: Boolean,
    ) {
        if (view.destroyed) return
        val (rules, handler) = view.listeners[name] ?: return
        if (!rules.any { matchesOrigin(it, origin) }) return

        val payloadProxy = InvocationHandler { _, method, _ ->
            when (method.name) {
                "getType" -> 0
                "getAsString" -> data
                "getAsArrayBuffer" -> data.toByteArray()
                else -> null
            }
        }
        val messageProxy = InvocationHandler { _, method, _ ->
            when (method.name) {
                "getMessagePayload" -> payloadProxy
                "getData" -> data
                "getPorts" -> emptyArray<InvocationHandler>()
                else -> null
            }
        }
        val replyProxy = InvocationHandler { _, method, args ->
            if (method.name == "postMessage") {
                val text = args?.getOrNull(0) as? String ?: return@InvocationHandler null
                send("eval", view.id) {
                    put(
                        "script",
                        "(()=>{const o=window[${JsonPrimitive(name)}];o&&typeof o.onmessage==='function'&&o.onmessage({data:${JsonPrimitive(text)}});})()",
                    )
                }
            }
            null
        }

        runCatching {
            handler.invoke(null, postMessageMethod, arrayOf(view, messageProxy, Uri.parse(origin), isMainFrame, replyProxy))
        }.onFailure { err ->
            System.err.println("web message listener $name failed: $err")
            err.printStackTrace()
        }
    }

    fun matchesOrigin(rule: String, origin: String): Boolean {
        if (rule == "*") return true
        if (!rule.contains("*.")) return rule.trimEnd('/') == origin
        val parts = rule.split("://", limit = 2)
        val scheme = parts[0]
        val host = parts.getOrElse(1) { "" }.removePrefix("*.")
        val originParts = origin.split("://", limit = 2)
        return originParts.size == 2 &&
            originParts[0] == scheme &&
            (originParts[1] == host || originParts[1].endsWith(".$host"))
    }
}
