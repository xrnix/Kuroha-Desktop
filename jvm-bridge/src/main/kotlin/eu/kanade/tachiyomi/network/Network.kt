@file:JvmName("RequestsKt")

package eu.kanade.tachiyomi.network

import android.content.Context
import io.kuroha.bridge.WebViewBridge
import okhttp3.Cache
import okhttp3.CacheControl
import okhttp3.ConnectionPool
import okhttp3.Cookie
import okhttp3.CookieJar
import okhttp3.Dispatcher
import okhttp3.FormBody
import okhttp3.Headers
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Interceptor
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.Response
import uy.kohesive.injekt.Injekt
import uy.kohesive.injekt.api.get
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit

private val TEN_MIN_CACHE = CacheControl.Builder().maxAge(10, TimeUnit.MINUTES).build()
private val NO_HEADERS = Headers.Builder().build()
private val NO_BODY: RequestBody = FormBody.Builder().build()
private val DESKTOP_OR_MOBILE_UA = Regex("Chrome/|Chromium/|Firefox/|\\((iPhone|iPad|iPod|Macintosh);")

fun GET(
    url: String,
    headers: Headers = NO_HEADERS,
    cache: CacheControl = TEN_MIN_CACHE,
): Request = GET(url.toHttpUrl(), headers, cache)

fun GET(
    url: HttpUrl,
    headers: Headers = NO_HEADERS,
    cache: CacheControl = TEN_MIN_CACHE,
): Request = Request.Builder().url(url).headers(headers).cacheControl(cache).build()

fun POST(
    url: String,
    headers: Headers = NO_HEADERS,
    body: RequestBody = NO_BODY,
    cache: CacheControl = TEN_MIN_CACHE,
): Request = Request.Builder().url(url).post(body).headers(headers).cacheControl(cache).build()

class HttpException(val code: Int) : IllegalStateException("HTTP error $code")

class NetworkHelper(context: Context) {
    val cookieJar = PersistentCookieStore(File(context.filesDir, "cookies.txt"))
    val userAgents = HostAgentRegistry(File(context.filesDir, "useragents.txt"))

    val client: OkHttpClient = OkHttpClient.Builder()
        .dispatcher(Dispatcher().apply {
            maxRequests = 64
            maxRequestsPerHost = 12
        })
        .connectionPool(ConnectionPool(12, 2, TimeUnit.MINUTES))
        .connectTimeout(30, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .callTimeout(2, TimeUnit.MINUTES)
        .cache(Cache(File(context.cacheDir, "network"), 5L * 1024 * 1024))
        .addInterceptor(UncaughtExceptionInterceptor())
        .addInterceptor(UserAgentInterceptor())
        .addInterceptor(CloudflareInterceptor())
        .addNetworkInterceptor(userAgents)
        .cookieJar(cookieJar)
        .build()

    companion object {
        const val USER_AGENT =
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36"
    }
}

class UncaughtExceptionInterceptor : Interceptor {
    override fun intercept(chain: Interceptor.Chain): Response =
        try {
            chain.proceed(chain.request())
        } catch (err: Exception) {
            throw (err as? IOException ?: IOException(err))
        }
}

class UserAgentInterceptor : Interceptor {
    override fun intercept(chain: Interceptor.Chain): Response {
        val req = chain.request()
        if (!req.header("User-Agent").isNullOrEmpty()) {
            return chain.proceed(req)
        }
        val next = req.newBuilder()
            .removeHeader("User-Agent")
            .addHeader("User-Agent", NetworkHelper.USER_AGENT)
            .build()
        return chain.proceed(next)
    }
}

class HostAgentRegistry(private val backingFile: File) : Interceptor {
    private val map = ConcurrentHashMap<String, String>()

    init {
        if (backingFile.exists()) {
            for (row in backingFile.readLines()) {
                val tab = row.indexOf('\t')
                if (tab > 0) {
                    map[row.substring(0, tab)] = row.substring(tab + 1)
                }
            }
        }
    }

    fun set(host: String, userAgent: String) {
        map[host] = userAgent
        val staged = File("${backingFile.path}.tmp")
        staged.writeText(map.entries.joinToString("") { "${it.key}\t${it.value}\n" })
        Files.move(
            staged.toPath(),
            backingFile.toPath(),
            StandardCopyOption.REPLACE_EXISTING,
            StandardCopyOption.ATOMIC_MOVE,
        )
    }

    fun forHost(host: String): String? {
        var cursor: String? = host
        while (cursor != null) {
            map[cursor]?.let { return it }
            val dot = cursor.indexOf('.')
            if (dot < 0) break
            val parent = cursor.substring(dot + 1)
            cursor = parent.takeIf { '.' in it }
        }
        return null
    }

    override fun intercept(chain: Interceptor.Chain): Response {
        val req = chain.request()
        val ua = forHost(req.url.host)?.takeIf(::isStandardUa) ?: return chain.proceed(req)
        return chain.proceed(req.newBuilder().header("User-Agent", ua).build())
    }
}

private fun isStandardUa(ua: String): Boolean = DESKTOP_OR_MOBILE_UA.containsMatchIn(ua)

class BotChallengeException(
    val url: String,
    val userAgent: String,
) : IOException("Cloudflare challenge at $url")

private fun needsBrowserBridge(host: String): Boolean {
    if (BrowserTransport.handles(host)) return true
    val ua = Injekt.get<NetworkHelper>().userAgents.forHost(host) ?: return false
    return !isStandardUa(ua)
}

class CloudflareInterceptor : Interceptor {
    override fun intercept(chain: Interceptor.Chain): Response {
        val req = chain.request()
        if (needsBrowserBridge(req.url.host)) {
            return BrowserTransport.fetch(req)
        }
        val resp = chain.proceed(req)
        if (looksLikeChallenge(resp)) {
            resp.close()
            val net = Injekt.get<NetworkHelper>()
            val ua = net.userAgents.forHost(req.url.host)
                ?: req.header("User-Agent")
                ?: NetworkHelper.USER_AGENT
            throw BotChallengeException(req.url.toString(), ua)
        }
        return resp
    }

    private fun looksLikeChallenge(resp: Response): Boolean {
        if (resp.code != 403 && resp.code != 503) return false
        if (!resp.header("Server").orEmpty().startsWith("cloudflare")) return false
        return resp.header("cf-mitigated") == "challenge" ||
            resp.header("Content-Type").orEmpty().startsWith("text/html")
    }
}

class PersistentCookieStore(private val backingFile: File) : CookieJar {
    private val entries = LinkedHashMap<String, Cookie>()

    init {
        if (backingFile.exists()) {
            for (row in backingFile.readLines()) {
                val tab = row.indexOf('\t')
                if (tab <= 0) continue
                val url = row.substring(0, tab).toHttpUrlOrNull() ?: continue
                Cookie.parse(url, row.substring(tab + 1))?.let { entries[keyFor(it)] = it }
            }
        }
    }

    private fun keyFor(c: Cookie): String = "${c.name}|${c.domain}|${c.path}"

    @Synchronized
    override fun saveFromResponse(url: HttpUrl, cookies: List<Cookie>) {
        for (c in cookies) {
            entries[keyFor(c)] = c
        }
        persist()
        WebViewBridge.cookieJarSynced(url.toString(), cookies.map { it.toString() })
    }

    @Synchronized
    override fun loadForRequest(url: HttpUrl): List<Cookie> {
        val now = System.currentTimeMillis()
        entries.values.removeIf { it.expiresAt < now }
        return entries.values.filter { it.matches(url) }
    }

    fun add(url: HttpUrl, setCookies: List<String>) {
        val parsed = setCookies.map { raw ->
            Cookie.parse(url, raw) ?: throw IllegalArgumentException("bad cookie: $raw")
        }
        saveFromResponse(url, parsed)
    }

    private fun persist() {
        val now = System.currentTimeMillis()
        val staged = File("${backingFile.path}.tmp")
        val text = buildString {
            for (c in entries.values) {
                if (c.persistent && c.expiresAt > now) {
                    val scheme = if (c.secure) "https" else "http"
                    append(scheme).append("://").append(c.domain).append(c.path)
                    append('\t').append(c.toString()).append('\n')
                }
            }
        }
        staged.writeText(text)
        Files.move(
            staged.toPath(),
            backingFile.toPath(),
            StandardCopyOption.REPLACE_EXISTING,
            StandardCopyOption.ATOMIC_MOVE,
        )
    }
}

class JavaScriptEngine(context: Context) {
    suspend fun <T> evaluate(script: String): T =
        throw UnsupportedOperationException("JavaScriptEngine is not available in this host")
}
