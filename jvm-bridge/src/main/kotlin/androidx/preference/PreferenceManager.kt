package androidx.preference

import android.content.Context
import android.content.SharedPreferences

/** Desktop `PreferenceManager`; the default file is shared across an extension package. */
class PreferenceManager private constructor() {

	companion object {
		const val KEY_HAS_SET_DEFAULT_VALUES = "_has_set_default_values"

		@JvmStatic
		fun getDefaultSharedPreferences(context: Context?): SharedPreferences =
			(context ?: Context()).getSharedPreferences("default", Context.MODE_PRIVATE)

		@JvmStatic
		fun getDefaultSharedPreferencesName(context: Context?): String = "default"
	}
}
