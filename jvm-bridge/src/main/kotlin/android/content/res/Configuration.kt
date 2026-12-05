package android.content.res

import java.util.Locale

/** Minimal configuration value used by extensions that localise strings through resources. */
class Configuration {

	@JvmField
	var locale: Locale = Locale.getDefault()

	fun getLocales(): android.os.LocaleList = android.os.LocaleList.forLanguageTags(locale.toLanguageTag())

	@JvmField
	var uiMode: Int = 0

	@JvmField
	var orientation: Int = 0

	@JvmField
	var screenWidthDp: Int = 0

	@JvmField
	var screenHeightDp: Int = 0
}
