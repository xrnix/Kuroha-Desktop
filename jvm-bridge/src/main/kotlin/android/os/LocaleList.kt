package android.os

import java.util.Locale

/** `android.os.LocaleList` over the JVM default locale chain. */
class LocaleList private constructor(private val locales: List<Locale>) {

	fun size(): Int = locales.size

	fun isEmpty(): Boolean = locales.isEmpty()

	fun get(index: Int): Locale = locales[index]

	fun toLanguageTags(): String = locales.joinToString(",") { it.toLanguageTag() }

	override fun toString(): String = toLanguageTags()

	companion object {
		@JvmStatic
		fun getDefault(): LocaleList = LocaleList(listOf(Locale.getDefault()))

		@JvmStatic
		fun getAdjustedDefault(): LocaleList = getDefault()

		@JvmStatic
		fun forLanguageTags(tags: String?): LocaleList {
			if (tags.isNullOrBlank()) return getDefault()
			return LocaleList(tags.split(',').mapNotNull { runCatching { Locale.forLanguageTag(it.trim()) }.getOrNull() })
		}
	}
}
