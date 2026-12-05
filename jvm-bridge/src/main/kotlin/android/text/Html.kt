package android.text

import org.jsoup.Jsoup
import org.jsoup.nodes.Entities

/** Minimal `android.text.Spanned` contract. */
interface Spanned : CharSequence

class SpannedString(private val value: String) : Spanned {
	override val length: Int get() = value.length
	override fun get(index: Int): Char = value[index]
	override fun subSequence(startIndex: Int, endIndex: Int): CharSequence = value.subSequence(startIndex, endIndex)
	override fun toString(): String = value
}

/** Mutable text used by `EditText.getText()`. */
interface Editable : CharSequence {
	fun replace(st: Int, en: Int, text: CharSequence): Editable
	fun insert(where: Int, text: CharSequence): Editable
	fun delete(st: Int, en: Int): Editable
	fun append(text: CharSequence): Editable
	fun clear()
}

open class SpannableStringBuilder(private var value: CharSequence = "") : Editable {

	override val length: Int get() = value.length

	override fun get(index: Int): Char = value[index]

	override fun subSequence(startIndex: Int, endIndex: Int): CharSequence = value.subSequence(startIndex, endIndex)

	override fun replace(st: Int, en: Int, text: CharSequence): Editable {
		value = value.replaceRange(st.coerceIn(0, value.length), en.coerceIn(0, value.length), text)
		return this
	}

	override fun insert(where: Int, text: CharSequence): Editable {
		value = value.replaceRange(where.coerceIn(0, value.length), where.coerceIn(0, value.length), text)
		return this
	}

	override fun delete(st: Int, en: Int): Editable {
		value = value.replaceRange(st.coerceIn(0, value.length), en.coerceIn(0, value.length), "")
		return this
	}

	override fun append(text: CharSequence): Editable {
		value = "$value$text"
		return this
	}

	override fun clear() {
		value = ""
	}

	override fun toString(): String = value.toString()
}

/** `android.text.Html` implemented with Jsoup. */
object Html {
	const val FROM_HTML_MODE_LEGACY: Int = 0
	const val FROM_HTML_MODE_COMPACT: Int = 63

	@JvmStatic
	fun fromHtml(source: String?): Spanned = SpannedString(toText(source))

	@JvmStatic
	fun fromHtml(source: String?, flags: Int): Spanned = SpannedString(toText(source))

	@JvmStatic
	fun fromHtml(
		source: String?,
		imageGetter: ImageGetter?,
		tagHandler: TagHandler?,
	): Spanned = SpannedString(toText(source))

	@JvmStatic
	fun toHtml(text: Spanned?): String =
		text?.toString()?.let { Entities.escape(it) } ?: ""

	@JvmStatic
	fun escapeHtml(text: CharSequence?): String = Entities.escape(text?.toString().orEmpty())

	private fun toText(source: String?): String {
		if (source.isNullOrEmpty()) return ""
		return runCatching {
			val prepared = source
				.replace(Regex("(?i)<br\\s*/?>"), "\n")
				.replace(Regex("(?i)</p>\\s*<p[^>]*>"), "\n")
			Jsoup.parse(prepared).wholeText().trim()
		}.getOrDefault(source)
	}

	fun interface ImageGetter {
		fun getDrawable(source: String?): Any?
	}

	fun interface TagHandler {
		fun handleTag(opening: Boolean, tag: String?, output: Editable?, xmlReader: Any?)
	}
}
