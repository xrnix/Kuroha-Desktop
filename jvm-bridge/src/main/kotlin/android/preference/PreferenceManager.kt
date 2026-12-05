package android.preference

import android.content.Context
import android.content.SharedPreferences

/** Deprecated `android.preference.PreferenceManager`, still referenced by older extensions. */
class PreferenceManager private constructor() {

	companion object {
		@JvmStatic
		fun getDefaultSharedPreferences(context: Context?): SharedPreferences =
			(context ?: Context()).getSharedPreferences("default", Context.MODE_PRIVATE)
	}
}
