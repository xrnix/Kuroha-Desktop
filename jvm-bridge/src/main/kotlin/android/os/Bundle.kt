package android.os

/** Minimal `Bundle`: a typed string-keyed map, enough for extension intent extras. */
open class Bundle {

	private val values = LinkedHashMap<String, Any?>()

	open fun putString(key: String, value: String?) = apply { values[key] = value }

	open fun putCharSequence(key: String, value: CharSequence?) = apply { values[key] = value }

	open fun putInt(key: String, value: Int) = apply { values[key] = value }

	open fun putLong(key: String, value: Long) = apply { values[key] = value }

	open fun putFloat(key: String, value: Float) = apply { values[key] = value }

	open fun putBoolean(key: String, value: Boolean) = apply { values[key] = value }

	open fun putStringArrayList(key: String, value: ArrayList<String>?) = apply { values[key] = value }

	open fun putAll(other: Bundle) = apply { values.putAll(other.values) }

	open fun getString(key: String): String? = values[key] as? String

	open fun getCharSequence(key: String): CharSequence? = values[key] as? CharSequence

	open fun getInt(key: String, defaultValue: Int = 0): Int = values[key] as? Int ?: defaultValue

	open fun getLong(key: String, defaultValue: Long = 0L): Long = values[key] as? Long ?: defaultValue

	open fun getFloat(key: String, defaultValue: Float = 0f): Float = values[key] as? Float ?: defaultValue

	open fun getBoolean(key: String, defaultValue: Boolean = false): Boolean = values[key] as? Boolean ?: defaultValue

	@Suppress("UNCHECKED_CAST")
	open fun getStringArrayList(key: String): ArrayList<String>? = values[key] as? ArrayList<String>

	open fun containsKey(key: String): Boolean = values.containsKey(key)

	open fun remove(key: String) {
		values.remove(key)
	}

	open fun keySet(): Set<String> = values.keys

	open fun isEmpty(): Boolean = values.isEmpty()

	open fun size(): Int = values.size

	open fun clear() = values.clear()

	open fun get(key: String): Any? = values[key]
}
