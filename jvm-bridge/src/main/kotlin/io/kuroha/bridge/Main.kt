@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package io.kuroha.bridge

import android.app.Application
import android.content.Context
import eu.kanade.tachiyomi.network.BrowserTransport
import eu.kanade.tachiyomi.network.BotChallengeException
import eu.kanade.tachiyomi.network.GET
import eu.kanade.tachiyomi.network.NetworkHelper
import eu.kanade.tachiyomi.network.awaitSuccess
import eu.kanade.tachiyomi.source.CatalogueSource
import eu.kanade.tachiyomi.source.Source
import eu.kanade.tachiyomi.source.SourceFactory
import eu.kanade.tachiyomi.source.model.MangasPage
import eu.kanade.tachiyomi.source.model.Page
import eu.kanade.tachiyomi.source.model.SChapter
import eu.kanade.tachiyomi.source.model.SManga
import eu.kanade.tachiyomi.source.model.UpdateStrategy
import eu.kanade.tachiyomi.source.online.HttpSource
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.float
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import kotlinx.serialization.protobuf.ProtoBuf
import okhttp3.HttpUrl.Companion.toHttpUrl
import okio.buffer
import okio.sink
import org.bouncycastle.jce.provider.BouncyCastleProvider
import uy.kohesive.injekt.Injekt
import uy.kohesive.injekt.api.addSingleton
import uy.kohesive.injekt.api.get
import java.io.File
import java.io.FileDescriptor
import java.io.FileOutputStream
import java.io.PrintStream
import java.net.URLClassLoader
import java.security.MessageDigest
import java.security.Security
import java.security.cert.Certificate
import java.util.HexFormat
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicReference
import java.util.jar.JarFile
import kotlin.system.exitProcess

private val PKG_PATTERN = Regex("""package="([^"]+)"""")
private val ENTRY_PATTERN =
    Regex("""android:name="tachiyomi\.extension\.class"\s+android:value="([^"]+)"""")
private val VERIFY_BUF = ThreadLocal.withInitial { ByteArray(16 * 1024) }
private val SHA256_DIGEST = ThreadLocal.withInitial { MessageDigest.getInstance("SHA-256") }

@OptIn(ExperimentalCoroutinesApi::class)
fun main(args: Array<String>) {
    IpcTransport.out = PrintStream(FileOutputStream(FileDescriptor.out), true, Charsets.UTF_8)
    System.setOut(System.err)

    if (Security.getProvider(BouncyCastleProvider.PROVIDER_NAME) == null) {
        Security.addProvider(BouncyCastleProvider())
    }

    val rootDir = args.firstOrNull()
        ?: System.getenv("KUROHA_HOST_DATA")
        ?: "${System.getProperty("user.home")}/.kuroha-bridge"
    Context.dataDir = File(rootDir)

    val app = Application()
    val downloadsDir = File(app.cacheDir, "downloads").apply {
        deleteRecursively()
        mkdirs()
    }

    Injekt.addSingleton<Application>(app)
    Injekt.addSingleton(NetworkHelper(app))
    Injekt.addSingleton(Json {
        ignoreUnknownKeys = true
        explicitNulls = false
    })
    Injekt.addSingleton<ProtoBuf>(ProtoBuf)

    val loadThreads = Runtime.getRuntime().availableProcessors().coerceIn(4, 12)
    val rpcDispatcher = Dispatchers.IO.limitedParallelism(16)
    val loadDispatcher = Dispatchers.IO.limitedParallelism(loadThreads)
    val ioScope = CoroutineScope(SupervisorJob() + rpcDispatcher)
    val engine = ExtensionEngine(downloadsDir, loadDispatcher, ioScope)

    runBlocking {
        val input = System.`in`.bufferedReader(Charsets.UTF_8)
        while (true) {
            val raw = input.readLine() ?: break
            if (raw.isBlank()) continue
            if (raw.contains("\"wvEvent\"")) {
                runCatching { WebViewBridge.onEvent(Json.parseToJsonElement(raw).jsonObject) }
                    .onFailure { it.printStackTrace() }
                continue
            }
            ioScope.launch {
                val reply = executeEnvelope(engine, raw)
                IpcTransport.send(reply.toString())
            }
        }
        withTimeoutOrNull(10_000) {
            ioScope.coroutineContext[Job]?.children?.forEach { it.join() }
        }
    }
    exitProcess(0)
}

private suspend fun executeEnvelope(engine: ExtensionEngine, raw: String): JsonObject {
    val payload = runCatching { Json.parseToJsonElement(raw).jsonObject }.getOrElse { err ->
        return buildJsonObject {
            put("id", JsonNull)
            put("error", "malformed json: ${err.message}")
        }
    }
    val reqId = payload["id"] ?: JsonNull
    return try {
        val result = engine.dispatch(payload)
        buildJsonObject {
            put("id", reqId)
            put("result", result)
        }
    } catch (err: Throwable) {
        err.printStackTrace()
        System.err.println(android.util.Log.RULE)
        buildJsonObject {
            put("id", reqId)
            put("error", unwrapCauses(err))
            extractChallenge(err)?.let { cf ->
                put(
                    "challenge",
                    buildJsonObject {
                        put("url", cf.url)
                        put("userAgent", cf.userAgent)
                    },
                )
            }
        }
    }
}

private fun unwrapCauses(err: Throwable): String =
    generateSequence(err) { it.cause }
        .joinToString(" <- ") { "${it::class.java.name}: ${it.message}" }

private fun extractChallenge(err: Throwable): BotChallengeException? =
    generateSequence(err) { it.cause }
        .filterIsInstance<BotChallengeException>()
        .firstOrNull()

class ExtensionEngine(
    private val downloadsDir: File = File(Application().cacheDir, "downloads").apply { mkdirs() },
    private val loadDispatcher: kotlinx.coroutines.CoroutineDispatcher = Dispatchers.IO,
    private val gcScope: CoroutineScope? = null,
) {
    private val catalog = ConcurrentHashMap<String, Source>()
    private val jarMutex = Any()
    private val pendingGc = AtomicReference<Job?>(null)

    private fun schedulePostLoadShrink() {
        val scope = gcScope ?: return
        val next = scope.launch {
            delay(2_000)
            System.gc()
        }
        pendingGc.getAndSet(next)?.cancel()
    }

    suspend fun dispatch(req: JsonObject): JsonElement {
        val op = req.requireString("op")
        return when (op) {
            "load" -> {
                val loaded = withContext(loadDispatcher) {
                    loadExtensionJar(File(req.requireString("jar")), req.requireString("signingKey"))
                }
                schedulePostLoadShrink()
                JsonArray(loaded.map { it.encodeSummary() })
            }
            "popular" -> req.resolveSource().getPopularManga(req.pageIndex()).encodePage()
            "latest" -> req.resolveSource().getLatestUpdates(req.pageIndex()).encodePage()
            "filters" -> req.resolveSource().getFilterList().toJson()
            "search" -> handleSearch(req.resolveSource(), req.pageIndex(), req).encodePage()
            "update" -> handleUpdate(req.resolveSource(), req)
            "pages" -> {
                val chapter = decodeChapter(req["chapter"]!!.jsonObject)
                JsonArray(req.resolveSource().getPageList(chapter).map { it.encodePageRef() })
            }
            "download" -> fetchPageAsset(req.resolveSource(), req)
            "setCookies" -> {
                val url = req.requireString("url").toHttpUrl()
                val cookies = req["cookies"]!!.jsonArray.map { it.jsonPrimitive.content }
                Injekt.get<NetworkHelper>().cookieJar.add(url, cookies)
                JsonPrimitive(true)
            }
            "setUserAgent" -> {
                val host = req.requireString("url").toHttpUrl().host
                Injekt.get<NetworkHelper>().userAgents.set(host, req.requireString("userAgent"))
                JsonPrimitive(true)
            }
            "browserOnly" -> {
                BrowserTransport.add(req.requireString("url").toHttpUrl().host)
                JsonPrimitive(true)
            }
            "settings" -> buildPrefList(req.resolveSource())
            "updateExtensionPref" -> applyPrefValue(req.resolveSource(), req.requireString("key"), req["value"] ?: JsonNull)
            "cookies" -> {
                val url = req.requireString("url").toHttpUrl()
                val list = Injekt.get<NetworkHelper>().cookieJar.loadForRequest(url)
                JsonArray(list.map { JsonPrimitive("${it.name}=${it.value}") })
            }
            else -> throw IllegalArgumentException("unknown op")
        }
    }

    private fun JsonObject.requireString(key: String): String =
        this[key]?.jsonPrimitive?.content ?: throw IllegalArgumentException("missing '$key'")

    private fun JsonObject.resolveSource(): Source {
        val id = requireString("source")
        return catalog[id] ?: throw IllegalArgumentException("unknown source $id")
    }

    private fun JsonObject.pageIndex(): Int = this["page"]?.jsonPrimitive?.int ?: 1

    private suspend fun handleSearch(source: Source, page: Int, req: JsonObject): MangasPage {
        val filters = source.getFilterList()
        (req["filters"] as? JsonArray)?.let { filters.applyJson(it) }
        val query = req["query"]?.jsonPrimitive?.content ?: ""
        val primary = source.getSearchManga(page, query, filters)
        if (page == 1 && primary.mangas.isEmpty()) {
            flipQuoteVariant(query)?.let { swapped ->
                return source.getSearchManga(1, swapped, filters)
            }
        }
        return primary
    }

    private suspend fun handleUpdate(source: Source, req: JsonObject): JsonObject {
        val manga = decodeManga(req["manga"]!!.jsonObject)
        val existing = req["chapters"]?.jsonArray?.map { decodeChapter(it.jsonObject) } ?: emptyList()
        val needDetails = req["needsDetails"]?.jsonPrimitive?.booleanOrNull ?: true
        val needChapters = req["needsChapters"]?.jsonPrimitive?.booleanOrNull ?: true
        val update = source.getMangaUpdate(manga, existing, needDetails, needChapters)

        if (runCatching { update.manga.url }.isFailure) update.manga.url = manga.url
        if (runCatching { update.manga.title }.isFailure) update.manga.title = manga.title

        return buildJsonObject {
            put("manga", update.manga.encodeDetails())
            put("chapters", JsonArray(update.chapters.map { it.encodeChapter() }))
        }
    }

    private suspend fun fetchPageAsset(source: Source, req: JsonObject): JsonPrimitive {
        val http = source as? HttpSource ?: throw IllegalArgumentException("source is not HttpSource")
        val request = (req["page"] as? JsonObject)?.let { obj ->
            val p = Page(
                obj["index"]!!.jsonPrimitive.int,
                obj.optString("url") ?: "",
                obj.optString("imageUrl"),
            )
            if (p.imageUrl == null) p.imageUrl = http.getImageUrl(p)
            http.hostImageRequest(p)
        } ?: GET(req["url"]!!.jsonPrimitive.content, http.headers)

        if (!downloadsDir.exists()) downloadsDir.mkdirs()
        val temp = File.createTempFile("img", ".bin", downloadsDir)
        try {
            http.client.newCall(request).awaitSuccess().use { resp ->
                temp.sink().buffer().use { it.writeAll(resp.body.source()) }
            }
        } catch (err: Throwable) {
            temp.delete()
            throw err
        }
        return JsonPrimitive(temp.path)
    }

    private fun loadExtensionJar(jar: File, expectedSigner: String): List<Source> {
        val xml = verifyAndReadManifest(jar, expectedSigner)
        val pkg = PKG_PATTERN.find(xml)?.groupValues?.get(1)
        val entryAttr = ENTRY_PATTERN.find(xml)?.groupValues?.get(1)
            ?: throw IllegalArgumentException("missing tachiyomi.extension.class in manifest")

        val cl = URLClassLoader(arrayOf(jar.toURI().toURL()), ExtensionEngine::class.java.classLoader)
        val created = synchronized(jarMutex) {
            entryAttr.split(';')
                .map { if (it.startsWith(".")) "$pkg$it" else it }
                .flatMap { fqcn ->
                    when (val instance = cl.loadClass(fqcn).getDeclaredConstructor().newInstance()) {
                        is SourceFactory -> instance.createSources()
                        is Source -> listOf(instance)
                        else -> throw IllegalArgumentException("$fqcn does not implement Source")
                    }
                }
        }
        created.forEach { catalog[it.id.toString()] = it }
        return created
    }

    private fun verifyAndReadManifest(jar: File, expectedSigner: String): String =
        JarFile(jar, true).use { jf ->
            val signerHashes = HashSet<String>()
            val uniqueCerts = HashSet<Certificate>()
            val scratch = VERIFY_BUF.get()
            val sha256 = SHA256_DIGEST.get()
            for (entry in jf.entries()) {
                if (entry.isDirectory || entry.name.startsWith("META-INF/")) continue
                jf.getInputStream(entry).use { stream ->
                    while (stream.read(scratch) >= 0) Unit
                }
                val entryCerts = entry.codeSigners?.map { it.signerCertPath.certificates.first() }
                    ?: throw SecurityException("unsigned jar entry: ${entry.name}")
                for (cert in entryCerts) {
                    if (uniqueCerts.add(cert)) {
                        sha256.reset()
                        signerHashes += HexFormat.of().formatHex(sha256.digest(cert.encoded))
                    }
                }
            }
            if (signerHashes != setOf(expectedSigner.lowercase())) {
                throw SecurityException("unexpected signer $signerHashes (expected $expectedSigner)")
            }
            val mfEntry = jf.getEntry("AndroidManifest.xml")
                ?: throw IllegalArgumentException("missing AndroidManifest.xml")
            jf.getInputStream(mfEntry).use { it.readAllBytes().toString(Charsets.UTF_8) }
        }
}

private fun Source.encodeSummary(): JsonObject = buildJsonObject {
    put("id", id.toString())
    put("name", name)
    put("lang", (this@encodeSummary as? CatalogueSource)?.lang ?: "")
    put("supportsLatest", supportsLatest)
    (this@encodeSummary as? HttpSource)?.let { put("baseUrl", it.baseUrl) }
}

private fun MangasPage.encodePage(): JsonObject = buildJsonObject {
    put("mangas", JsonArray(mangas.map { it.encodeDetails() }))
    put("hasNextPage", hasNextPage)
}

private fun SManga.encodeDetails(): JsonObject = buildJsonObject {
    put("url", runCatching { url }.getOrNull())
    put("title", runCatching { title }.getOrNull())
    put("thumbnailUrl", thumbnail_url)
    put("artist", artist)
    put("author", author)
    put("description", description)
    put("genre", genre)
    put("status", status)
    put("updateStrategy", update_strategy.name)
    put("initialized", initialized)
    put("memo", memo)
}

private fun SChapter.encodeChapter(): JsonObject = buildJsonObject {
    put("url", runCatching { url }.getOrNull())
    put("name", runCatching { name }.getOrNull())
    put("chapterNumber", chapter_number)
    put("scanlator", scanlator)
    put("dateUpload", date_upload)
    put("memo", memo)
}

private fun Page.encodePageRef(): JsonObject = buildJsonObject {
    put("index", index)
    put("url", url)
    put("imageUrl", imageUrl)
}

private fun JsonObject.optString(key: String): String? =
    (this[key] as? JsonPrimitive)?.takeIf { it !is JsonNull }?.content

private fun decodeManga(obj: JsonObject): SManga = SManga.create().apply {
    url = obj.optString("url") ?: throw IllegalArgumentException("manga.url")
    title = obj.optString("title") ?: ""
    thumbnail_url = obj.optString("thumbnailUrl")
    artist = obj.optString("artist")
    author = obj.optString("author")
    description = obj.optString("description")
    genre = obj.optString("genre")
    status = obj["status"]?.jsonPrimitive?.int ?: 0
    update_strategy = obj.optString("updateStrategy")
        ?.let(UpdateStrategy::valueOf)
        ?: UpdateStrategy.ALWAYS_UPDATE
    initialized = obj["initialized"]?.jsonPrimitive?.boolean ?: false
    (obj["memo"] as? JsonObject)?.let { memo = it }
}

private fun decodeChapter(obj: JsonObject): SChapter = SChapter.create().apply {
    url = obj.optString("url") ?: throw IllegalArgumentException("chapter.url")
    name = obj.optString("name") ?: ""
    chapter_number = obj["chapterNumber"]?.jsonPrimitive?.float ?: -1f
    scanlator = obj.optString("scanlator")
    date_upload = obj["dateUpload"]?.jsonPrimitive?.long ?: 0L
    (obj["memo"] as? JsonObject)?.let { memo = it }
}

internal fun flipQuoteVariant(input: String): String? {
    var changed = false
    val swapped = buildString(input.length) {
        for (ch in input) {
            when (ch) {
                '\'' -> { append('\u2019'); changed = true }
                '\u2019' -> { append('\''); changed = true }
                else -> append(ch)
            }
        }
    }
    return if (changed) swapped else null
}
