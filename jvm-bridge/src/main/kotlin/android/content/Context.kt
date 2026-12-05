package android.content

import android.content.res.Resources
import java.io.File

/**
 * Minimal desktop stand-in for Android's `Context`. Extensions only rely on preferences, the files
 * directory and package metadata; everything that needs a real Activity/Service is unsupported.
 */
open class Context {

	open fun getSharedPreferences(name: String, mode: Int): SharedPreferences =
		SharedPreferencesProvider.get(name)

	open val applicationContext: Context
		get() = this

	open val resources: Resources
		get() = Resources()

	open val filesDir: File
		get() = dataDir

	open val cacheDir: File
		get() = File(dataDir, "cache").apply { mkdirs() }

	open val packageName: String
		get() = "org.koitharu.kotatsu.desktop"

	open fun getString(resId: Int): String = ""

	open fun getText(resId: Int): CharSequence = ""

	companion object {
		const val MODE_PRIVATE = 0
		const val MODE_WORLD_READABLE = 1
		const val MODE_WORLD_WRITEABLE = 2
		const val MODE_MULTI_PROCESS = 4

		@Volatile
		var dataDir: File = File(System.getProperty("user.home"), ".kuroha")
			set(value) {
				field = value
				SharedPreferencesProvider.directory = File(value, "shared_prefs")
			}
	}
}
