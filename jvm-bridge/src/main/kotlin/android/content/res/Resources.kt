package android.content.res

/**
 * Minimal desktop stand-in for Android resources. Extensions normally only reach resources when a
 * helper calls `context.getString(...)`; there is no resource table on the desktop, so every lookup
 * resolves to an empty value instead of throwing `NoClassDefFoundError`.
 */
class Resources {

	val displayMetrics: android.util.DisplayMetrics = android.util.DisplayMetrics()

	fun getString(resId: Int): String = ""

	fun getString(resId: Int, vararg formatArgs: Any?): String = ""

	fun getText(resId: Int): CharSequence = ""

	fun getIdentifier(name: String?, defType: String?, defPackage: String?): Int = 0

	fun getColor(resId: Int): Int = 0

	fun getDimension(resId: Int): Float = 0f

	fun getBoolean(resId: Int): Boolean = false

	fun getConfiguration(): Configuration = Configuration()

	fun updateConfiguration(config: Configuration?, metrics: Any?) = Unit

	companion object {
		@JvmStatic
		fun getSystem(): Resources = system

		private val system = Resources()
	}
}
