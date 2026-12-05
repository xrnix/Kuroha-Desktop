package android.webkit

import android.content.Context
import android.webkit.WebSettings

/** `android.webkit.MimeTypeMap` over the JVM's file-name map plus a few common web types. */
class MimeTypeMap private constructor() {

	private val extensionToMime = HashMap<String, String>()
	private val mimeToExtension = HashMap<String, String>()

	init {
		register("html", "text/html")
		register("htm", "text/html")
		register("css", "text/css")
		register("js", "application/javascript")
		register("json", "application/json")
		register("xml", "application/xml")
		register("txt", "text/plain")
		register("jpg", "image/jpeg")
		register("jpeg", "image/jpeg")
		register("png", "image/png")
		register("gif", "image/gif")
		register("webp", "image/webp")
		register("avif", "image/avif")
		register("svg", "image/svg+xml")
		register("ico", "image/x-icon")
		register("mp4", "video/mp4")
		register("webm", "video/webm")
		register("mp3", "audio/mpeg")
		register("m4a", "audio/mp4")
		register("pdf", "application/pdf")
		register("zip", "application/zip")
		register("epub", "application/epub+zip")
		register("cbz", "application/vnd.comicbook+zip")
	}

	private fun register(extension: String, mime: String) {
		extensionToMime[extension] = mime
		mimeToExtension.putIfAbsent(mime, extension)
	}

	fun getMimeTypeFromExtension(extension: String?): String? {
		val ext = extension?.trim()?.lowercase()?.removePrefix(".") ?: return null
		extensionToMime[ext]?.let { return it }
		return runCatching {
			java.net.URLConnection.guessContentTypeFromName("file.$ext")
		}.getOrNull()
	}

	fun getExtensionFromMimeType(mimeType: String?): String? {
		val mime = mimeType?.substringBefore(';')?.trim()?.lowercase() ?: return null
		return mimeToExtension[mime]
	}

	fun hasExtension(extension: String?): Boolean = getMimeTypeFromExtension(extension) != null

	fun hasMimeType(mimeType: String?): Boolean = getExtensionFromMimeType(mimeType) != null

	companion object {
		private val instance = MimeTypeMap()

		@JvmStatic
		fun getSingleton(): MimeTypeMap = instance

		@JvmStatic
		fun getFileExtensionFromUrl(url: String?): String? {
			if (url.isNullOrBlank()) return null
			val path = url.substringBefore('?').substringBefore('#').substringAfterLast('/')
			val ext = path.substringAfterLast('.', "")
			return ext.takeIf { it.isNotEmpty() && it.all { c -> c.isLetterOrDigit() } }
		}

		@JvmStatic
		fun getDefaultUserAgent(context: Context?): String = WebSettings.getDefaultUserAgent(context)
	}
}
