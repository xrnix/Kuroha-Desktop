package eu.kanade.tachiyomi.network

import android.app.Application
import android.app.Dialog
import android.webkit.JavascriptInterface
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebView
import android.webkit.WebViewClient
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import okhttp3.Headers
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaTypeOrNull
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okio.Buffer
import uy.kohesive.injekt.Injekt
import uy.kohesive.injekt.api.get
import java.io.IOException
import java.util.Base64
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicInteger

private const val CHALLENGE_SETTLED_JS = """(() => {
  const blocked = /just a moment|attention required|un instant/i.test(document.title || '')
    || !!document.querySelector('#challenge-form, #challenge-running, #challenge-stage, #cf-challenge-running, [name="cf-turnstile-response"]');
  return document.readyState === 'complete' && !blocked && !!document.body && document.body.innerText.trim().length > 0;
})()"""

private val RESTRICTED_REQUEST_HEADERS = setOf(
    "host", "user-agent", "cookie", "referer", "origin", "content-length",
    "accept-encoding", "connection", "keep-alive", "te", "trailer",
    "transfer-encoding", "upgrade", "via", "expect", "date", "dnt",
)

private val STRIPPED_RESPONSE_HEADERS = setOf(
    "content-encoding", "content-length", "transfer-encoding",
)

/**
 * Proxies HTTP requests through an embedded browser view's `fetch()` when a
 * host rejects OkHttp even after clearing anti-bot checks.
 */
object BrowserTransport {
    private val enabledHosts = ConcurrentHashMap.newKeySet<String>()
    private val sessions = ConcurrentHashMap<String, BrowserSession>()
    private val pendingReplies = ConcurrentHashMap<Int, CompletableFuture<String>>()
    private val requestSeq = AtomicInteger(1)

    fun add(host: String) {
        enabledHosts += host
    }

    fun handles(host: String): Boolean = host in enabledHosts

    class JsBridge {
        @JavascriptInterface
        fun done(id: Int, payloadJson: String) {
            pendingReplies.remove(id)?.complete(payloadJson)
        }
    }

    private class BrowserSession(
        host: String,
        val origin: String,
        landingUrl: String,
    ) {
        val view = WebView(Application())
        val ready = CompletableFuture<Unit>()
        @Volatile var promptedUser = false

        init {
            val customUa = Injekt.get<NetworkHelper>().userAgents.forHost(host)
            view.getSettings().setUserAgentString(customUa ?: NetworkHelper.USER_AGENT)
            view.setWebViewClient(object : WebViewClient() {
                override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                    sessions.remove(host, this@BrowserSession)
                    return true
                }
            })
            view.addJavascriptInterface(JsBridge(), "KurohaFetch")
            view.loadUrl(landingUrl)

            Thread {
                for (attempt in 0 until 40) {
                    val evalResult = CompletableFuture<String>()
                    view.evaluateJavascript(CHALLENGE_SETTLED_JS) { evalResult.complete(it) }
                    if (runCatching { evalResult.get(5, TimeUnit.SECONDS) }.getOrNull() == "true") {
                        ready.complete(Unit)
                        return@Thread
                    }
                    Thread.sleep(1000)
                }
                ready.completeExceptionally(IOException("$origin failed to clear browser verification"))
            }.apply { isDaemon = true }.start()
        }
    }

    fun fetch(req: Request): Response {
        val url = req.url
        val origin = buildOrigin(url)
        val session = sessions.computeIfAbsent(url.host) { BrowserSession(url.host, origin, "$origin/") }

        try {
            session.ready.get(60, TimeUnit.SECONDS)
        } catch (err: Exception) {
            sessions.remove(url.host)
            throw IOException(err.cause?.message ?: "Browser session failed to open ${url.host}", err)
        }

        val initial = dispatchFetch(session, req, origin)
        if (initial.code != 403 || session.promptedUser) {
            return initial
        }

        initial.close()
        session.promptedUser = true
        presentInteractivePrompt(session)
        return dispatchFetch(session, req, origin)
    }

    private fun buildOrigin(url: HttpUrl): String {
        val defaultPort = HttpUrl.defaultPort(url.scheme)
        val portSuffix = if (url.port == defaultPort) "" else ":${url.port}"
        return "${url.scheme}://${url.host}$portSuffix"
    }

    private fun presentInteractivePrompt(session: BrowserSession) {
        val latch = CountDownLatch(1)
        Dialog(Application()).apply {
            setOnDismissListener { latch.countDown() }
            setContentView(session.view)
            show()
        }
        latch.await(5, TimeUnit.MINUTES)
    }

    private fun dispatchFetch(session: BrowserSession, req: Request, origin: String): Response {
        val id = requestSeq.getAndIncrement()
        val future = CompletableFuture<String>()
        pendingReplies[id] = future
        return try {
            session.view.evaluateJavascript(script(id, req, origin), null)
            toResponse(req, future.get(60, TimeUnit.SECONDS))
        } catch (err: TimeoutException) {
            throw IOException("Browser fetch timed out for ${req.url}", err)
        } finally {
            pendingReplies.remove(id)
        }
    }

    internal fun script(id: Int, req: Request, origin: String): String {
        val forwardHeaders = buildJsonObject {
            for ((name, value) in req.headers) {
                val lower = name.lowercase()
                if (lower !in RESTRICTED_REQUEST_HEADERS && !lower.startsWith("sec-") && !lower.startsWith("proxy-")) {
                    put(name, value)
                }
            }
            req.body?.contentType()?.let { mediaType ->
                if (req.header("Content-Type") == null) {
                    put("Content-Type", mediaType.toString())
                }
            }
        }

        val sameOriginReferrer = req.header("Referer")?.takeIf { it.startsWith("$origin/") }
        val encodedBody = req.body?.let { body ->
            val buf = Buffer()
            body.writeTo(buf)
            Base64.getEncoder().encodeToString(buf.readByteArray())
        }
        val jsBody = if (encodedBody == null) {
            "undefined"
        } else {
            "Uint8Array.from(atob(${JsonPrimitive(encodedBody)}), c => c.charCodeAt(0))"
        }
        val referrerProp = sameOriginReferrer?.let { "referrer: ${JsonPrimitive(it)}, " }.orEmpty()

        return """(async () => {
  const send = (obj) => window.KurohaFetch.done($id, JSON.stringify(obj));
  try {
    const res = await fetch(${JsonPrimitive(req.url.toString())}, {
      method: ${JsonPrimitive(req.method)},
      headers: $forwardHeaders,
      credentials: 'include',
      ${referrerProp}body: $jsBody
    });
    const bytes = new Uint8Array(await res.arrayBuffer());
    if (bytes.length > 3000000) return send({ error: 'Response exceeds 3 MB browser bridge limit' });
    let raw = '';
    for (let i = 0; i < bytes.length; i += 0x8000) {
      raw += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    send({ status: res.status, headers: [...res.headers], body: btoa(raw) });
  } catch (err) {
    send({ error: String(err) });
  }
})()"""
    }

    internal fun toResponse(req: Request, payloadJson: String): Response {
        val root = Json.parseToJsonElement(payloadJson).jsonObject
        root["error"]?.let { throw IOException(it.jsonPrimitive.content) }

        val headers = Headers.Builder().apply {
            for (entry in root["headers"]!!.jsonArray) {
                val pair = entry.jsonArray
                val name = pair[0].jsonPrimitive.content
                val value = pair[1].jsonPrimitive.content
                if (name.lowercase() !in STRIPPED_RESPONSE_HEADERS) {
                    add(name, value)
                }
            }
        }.build()

        val bodyBytes = Base64.getDecoder().decode(root["body"]!!.jsonPrimitive.content)
        val statusCode = root["status"]!!.jsonPrimitive.content.toInt()
        return Response.Builder()
            .request(req)
            .protocol(Protocol.HTTP_1_1)
            .code(statusCode)
            .message("")
            .headers(headers)
            .body(bodyBytes.toResponseBody(headers["Content-Type"]?.toMediaTypeOrNull()))
            .build()
    }
}
