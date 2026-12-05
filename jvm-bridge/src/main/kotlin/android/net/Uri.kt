package android.net

import java.io.File
import java.net.URI
import java.net.URLDecoder
import java.net.URLEncoder

/**
 * Desktop `android.net.Uri`. Extension code mostly parses URLs and reads host/path/query, so this
 * keeps the original string and exposes the same accessors over `java.net.URI`.
 */
class Uri private constructor(
	private val raw: String,
	private val parsed: URI?,
) : Comparable<Uri> {

	fun isAbsolute(): Boolean = parsed?.isAbsolute ?: raw.contains(":")

	fun isOpaque(): Boolean = parsed?.isOpaque ?: false

	fun isHierarchical(): Boolean = parsed?.isAbsolute?.let { !parsed.isOpaque } ?: !isOpaque()

	fun getScheme(): String? = parsed?.scheme ?: raw.substringBefore(':', "").takeIf { it.isNotEmpty() }

	fun getAuthority(): String? = parsed?.rawAuthority

	fun getHost(): String? = parsed?.host

	fun getPort(): Int = parsed?.port ?: -1

	fun getPath(): String? = parsed?.path ?: runCatching { raw.substringAfter("://", "").substringAfter('/', "") }.getOrNull()

	fun getQuery(): String? = parsed?.query

	fun getFragment(): String? = parsed?.fragment

	fun getLastPathSegment(): String? =
		getPath()?.trimEnd('/')?.substringAfterLast('/')?.takeIf { it.isNotEmpty() }

	fun getPathSegments(): List<String> =
		getPath()?.trim('/')?.split('/')?.filter { it.isNotEmpty() } ?: emptyList()

	fun getQueryParameter(key: String): String? {
		val query = parsed?.rawQuery ?: raw.substringAfter('?', "").substringBefore('#')
		if (query.isEmpty()) return null
		return query.split('&').firstNotNullOfOrNull { pair ->
			if (decodeName(pair.substringBefore('=')) == key) {
				URLDecoder.decode(pair.substringAfter('=', ""), "UTF-8")
			} else {
				null
			}
		}
	}

	fun getQueryParameterNames(): Set<String> {
		val query = parsed?.rawQuery ?: raw.substringAfter('?', "").substringBefore('#')
		if (query.isEmpty()) return emptySet()
		return query.split('&').mapTo(LinkedHashSet()) { decodeName(it.substringBefore('=')) }
	}

	fun getQueryParameters(key: String): List<String> {
		val query = parsed?.rawQuery ?: raw.substringAfter('?', "").substringBefore('#')
		if (query.isEmpty()) return emptyList()
		return query.split('&').mapNotNull { pair ->
			if (decodeName(pair.substringBefore('=')) == key) {
				URLDecoder.decode(pair.substringAfter('=', ""), "UTF-8")
			} else {
				null
			}
		}
	}

	private fun decodeName(name: String): String = runCatching {
		URLDecoder.decode(name, "UTF-8")
	}.getOrDefault(name)

	fun buildUpon(): Builder = Builder()
		.scheme(getScheme())
		.authority(getAuthority())
		.path(getPath())
		.query(getQuery())
		.fragment(getFragment())

	fun normalizeScheme(): Uri = this

	override fun compareTo(other: Uri): Int = raw.compareTo(other.raw)

	override fun equals(other: Any?): Boolean = other is Uri && raw == other.raw

	override fun hashCode(): Int = raw.hashCode()

	override fun toString(): String = raw

	class Builder {
		private var scheme: String? = null
		private var authority: String? = null
		private var path: String? = null
		private val query = mutableListOf<Pair<String, String>>()
		private var fragment: String? = null

		fun scheme(scheme: String?): Builder = apply { this.scheme = scheme }

		fun authority(authority: String?): Builder = apply { this.authority = authority }

		fun encodedAuthority(authority: String?): Builder = authority(authority)

		fun path(path: String?): Builder = apply {
			this.path = path
		}

		fun encodedPath(path: String?): Builder = path(path)

		fun appendPath(newSegment: String?): Builder = apply {
			if (newSegment == null) return@apply
			val base = path?.trimEnd('/') ?: ""
			val encoded = encode(newSegment.trimStart('/'))
			path = "$base/$encoded"
		}

		/** Appends an already-encoded segment without touching the query. */
		fun appendEncodedPath(newSegment: String?): Builder = apply {
			if (newSegment == null) return@apply
			val base = path.orEmpty().trimEnd('/')
			path = if (base.isEmpty()) newSegment else "$base/${newSegment.trimStart('/')}"
		}

		fun query(query: String?): Builder = apply {
			this.query.clear()
			query?.split('&')?.forEach { pair ->
				if (pair.isNotEmpty()) this.query += pair.substringBefore('=') to pair.substringAfter('=', "")
			}
		}

		fun appendQueryParameter(key: String, value: String?): Builder = apply {
			if (value != null) query += key to value
		}

		/** All values appended for [key], in insertion order (Android parity). */
		fun getQueryParameters(key: String): List<String> = query.filter { it.first == key }.map { it.second }

		fun clearQuery(): Builder = apply { query.clear() }

		fun fragment(fragment: String?): Builder = apply { this.fragment = fragment }

		fun encodedFragment(fragment: String?): Builder = fragment(fragment)

		fun build(): Uri {
			val sb = StringBuilder()
			scheme?.let { sb.append(it).append(':') }
			authority?.let { sb.append("//").append(it) }
			path?.let { p -> if (authority != null && !p.startsWith('/')) sb.append('/'); sb.append(p) }
			if (query.isNotEmpty()) {
				sb.append('?')
				sb.append(query.joinToString("&") { (k, v) -> "${encode(k)}=${encode(v)}" })
			}
			fragment?.let { sb.append('#').append(it) }
			return parse(sb.toString())
		}

		private fun encode(value: String): String =
			URLEncoder.encode(value, "UTF-8").replace("+", "%20")
	}

	companion object {
		@JvmField
		val EMPTY: Uri = Uri("", null)

		@JvmStatic
		fun parse(uriString: String?): Uri {
			if (uriString.isNullOrEmpty()) return EMPTY
			val parsed = runCatching { URI(uriString) }.getOrNull()
				?: runCatching { URI(uriString.replace(" ", "%20")) }.getOrNull()
			return Uri(uriString, parsed)
		}

		@JvmStatic
		fun encode(value: String): String =
			URLEncoder.encode(value, "UTF-8").replace("+", "%20")

		@JvmStatic
		fun decode(value: String): String = URLDecoder.decode(value, "UTF-8")

		@JvmStatic
		fun fromFile(file: File): Uri = parse(file.toURI().toString())

		@JvmStatic
		fun fromParts(scheme: String?, ssp: String?, fragment: String?): Uri =
			parse(buildString {
				scheme?.let { append(it).append(':') }
				append(ssp.orEmpty())
				fragment?.let { append('#').append(it) }
			})

		@JvmStatic
		fun withAppendedPath(baseUri: Uri, pathSegment: String): Uri =
			baseUri.buildUpon().appendPath(pathSegment).build()
	}
}
