package eu.kanade.tachiyomi.source.online

import eu.kanade.tachiyomi.network.GET
import eu.kanade.tachiyomi.network.NetworkHelper
import eu.kanade.tachiyomi.source.CatalogueSource
import eu.kanade.tachiyomi.source.model.FilterList
import eu.kanade.tachiyomi.source.model.Page
import eu.kanade.tachiyomi.source.model.SChapter
import eu.kanade.tachiyomi.source.model.SManga
import okhttp3.Headers
import okhttp3.OkHttpClient
import okhttp3.Request
import uy.kohesive.injekt.injectLazy
import java.net.URI
import java.security.MessageDigest

abstract class HttpSource : CatalogueSource {
    protected val network: NetworkHelper by injectLazy()

    abstract val baseUrl: String
    open val homeUrl: String
        get() = baseUrl
    open val versionId: Int = 1

    override val id: Long by lazy { deriveSourceId(name, lang, versionId) }

    val headers: Headers by lazy { headersBuilder().build() }
    open val client: OkHttpClient
        get() = network.client

    protected open fun headersBuilder(): Headers.Builder =
        Headers.Builder().add("User-Agent", NetworkHelper.USER_AGENT)

    override fun toString(): String = "$name (${lang.uppercase()})"

    open suspend fun getImageUrl(page: Page): String =
        page.imageUrl ?: throw UnsupportedOperationException("$name has no image url")

    protected open fun imageRequest(page: Page): Request = GET(page.imageUrl!!, headers)

    internal fun hostImageRequest(page: Page): Request = imageRequest(page)

    fun SChapter.setUrlWithoutDomain(url: String) {
        this.url = stripOrigin(url)
    }

    fun SManga.setUrlWithoutDomain(url: String) {
        this.url = stripOrigin(url)
    }

    abstract fun getMangaUrl(manga: SManga): String

    abstract fun getChapterUrl(chapter: SChapter): String

    override val supportsRelatedMangas: Boolean
        get() = false
    override val disableRelatedMangasBySearch: Boolean
        get() = false
    override val disableRelatedMangas: Boolean
        get() = false

    override suspend fun fetchRelatedMangaList(manga: SManga): List<SManga> = emptyList()

    override fun getFilterList(): FilterList = FilterList()
}

private fun deriveSourceId(name: String, lang: String, versionId: Int): Long {
    val raw = "${name.lowercase()}/$lang/$versionId".toByteArray()
    val md5 = MessageDigest.getInstance("MD5").digest(raw)
    val packed = (0 until 8).fold(0L) { acc, idx ->
        (acc shl 8) or (md5[idx].toLong() and 0xFFL)
    }
    return packed and Long.MAX_VALUE
}

private fun stripOrigin(url: String): String {
    val parsed = runCatching { URI(url.replace(" ", "%20")) }.getOrNull() ?: return url
    val sb = StringBuilder(parsed.path.orEmpty())
    if (!parsed.query.isNullOrEmpty()) {
        sb.append('?').append(parsed.query)
    }
    if (!parsed.fragment.isNullOrEmpty()) {
        sb.append('#').append(parsed.fragment)
    }
    return sb.toString()
}
