package android.util

import java.util.Base64

/** `android.util.Base64` backed by `java.util.Base64`. */
object Base64 {

	const val DEFAULT = 0
	const val NO_PADDING = 1
	const val NO_WRAP = 2
	const val CRLF = 4
	const val URL_SAFE = 8
	const val NO_CLOSE = 16

	@JvmStatic
	fun encodeToString(input: ByteArray, flags: Int): String {
		val encoder = if (flags and URL_SAFE != 0) {
			Base64.getUrlEncoder()
		} else {
			Base64.getEncoder()
		}
		return (if (flags and NO_PADDING != 0) encoder.withoutPadding() else encoder).encodeToString(input)
	}

	@JvmStatic
	fun encode(input: ByteArray, flags: Int): ByteArray =
		encodeToString(input, flags).toByteArray(Charsets.US_ASCII)

	@JvmStatic
	fun decode(str: String, flags: Int): ByteArray {
		val normalized = if (flags and URL_SAFE != 0) str else str.replace('-', '+').replace('_', '/')
		val decoder = if (flags and URL_SAFE != 0) Base64.getUrlDecoder() else Base64.getMimeDecoder()
		return decoder.decode(normalized)
	}

	@JvmStatic
	fun decode(str: String, flags: Int, offset: Int, len: Int): ByteArray =
		decode(str.substring(offset, offset + len), flags)

	@JvmStatic
	fun decode(input: ByteArray, flags: Int): ByteArray = decode(String(input, Charsets.US_ASCII), flags)
}
