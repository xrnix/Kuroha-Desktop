package android.content

/** Minimal `ContextWrapper` for extensions that wrap the host context. */
open class ContextWrapper(
	private val base: Context? = null,
) : Context() {

	override fun getSharedPreferences(name: String, mode: Int): SharedPreferences =
		base?.getSharedPreferences(name, mode) ?: super.getSharedPreferences(name, mode)

	override val applicationContext: Context
		get() = base?.applicationContext ?: this

	override val resources: android.content.res.Resources
		get() = base?.resources ?: super.resources

	override val filesDir: java.io.File
		get() = base?.filesDir ?: super.filesDir

	override val cacheDir: java.io.File
		get() = base?.cacheDir ?: super.cacheDir

	override val packageName: String
		get() = base?.packageName ?: super.packageName
}
