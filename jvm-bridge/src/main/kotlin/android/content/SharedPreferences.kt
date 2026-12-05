package android.content

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.concurrent.CopyOnWriteArrayList

/**
 * Desktop implementation of Android's `SharedPreferences`.
 *
 * Each named preference file is a JSON object on disk, written atomically. Values keep their JSON
 * type so extensions that store booleans/ints/longs through an `Editor` read back the same type
 * they wrote.
 */
interface SharedPreferences {

	fun getAll(): Map<String, *>

	fun getString(key: String, defValue: String?): String?

	fun getStringSet(key: String, defValues: Set<String>?): Set<String>?

	fun getInt(key: String, defValue: Int): Int

	fun getLong(key: String, defValue: Long): Long

	fun getFloat(key: String, defValue: Float): Float

	fun getBoolean(key: String, defValue: Boolean): Boolean

	fun contains(key: String): Boolean

	fun edit(): Editor

	fun registerOnSharedPreferenceChangeListener(listener: OnSharedPreferenceChangeListener)

	fun unregisterOnSharedPreferenceChangeListener(listener: OnSharedPreferenceChangeListener)

	interface Editor {
		fun putString(key: String, value: String?): Editor
		fun putStringSet(key: String, values: Set<String>?): Editor
		fun putInt(key: String, value: Int): Editor
		fun putLong(key: String, value: Long): Editor
		fun putFloat(key: String, value: Float): Editor
		fun putBoolean(key: String, value: Boolean): Editor
		fun remove(key: String): Editor
		fun clear(): Editor
		fun commit(): Boolean
		fun apply()
	}

	fun interface OnSharedPreferenceChangeListener {
		fun onSharedPreferenceChanged(sharedPreferences: SharedPreferences?, key: String?)
	}
}

internal object SharedPreferencesProvider {

	@Volatile
	var directory: File = File(System.getProperty("user.home"), ".kuroha/shared_prefs")

	private val files = HashMap<String, SharedPreferencesImpl>()

	@Synchronized
	fun get(name: String): SharedPreferences {
		val safeName = name.replace(Regex("[^A-Za-z0-9._-]"), "_")
		return files.getOrPut(safeName) { SharedPreferencesImpl(File(directory, "$safeName.json")) }
	}
}

internal class SharedPreferencesImpl(
	private val file: File,
) : SharedPreferences {

	private val lock = Any()
	private val listeners = CopyOnWriteArrayList<SharedPreferences.OnSharedPreferenceChangeListener>()
	private val values = LinkedHashMap<String, JsonElement>()

	init {
		load()
	}

	private fun load() {
		val text = runCatching { file.readText() }.getOrNull()
		if (text.isNullOrBlank()) return
		runCatching {
			val json = kotlinx.serialization.json.Json.parseToJsonElement(text) as? JsonObject
			json?.forEach { (key, value) -> values[key] = value }
		}
	}

	override fun getAll(): Map<String, *> = synchronized(lock) {
		values.mapValues { (_, value) -> value.toAny() }
	}

	override fun getString(key: String, defValue: String?): String? = synchronized(lock) {
		val value = values[key] as? JsonPrimitive
		if (value == null || !value.isString) defValue else value.content
	}

	override fun getStringSet(key: String, defValues: Set<String>?): Set<String>? = synchronized(lock) {
		val value = values[key] as? JsonArray ?: return@synchronized defValues
		value.mapNotNullTo(LinkedHashSet()) { (it as? JsonPrimitive)?.takeIf(JsonPrimitive::isString)?.content }
	}

	override fun getInt(key: String, defValue: Int): Int = synchronized(lock) {
		(values[key] as? JsonPrimitive)?.content?.toIntOrNull() ?: defValue
	}

	override fun getLong(key: String, defValue: Long): Long = synchronized(lock) {
		(values[key] as? JsonPrimitive)?.content?.toLongOrNull() ?: defValue
	}

	override fun getFloat(key: String, defValue: Float): Float = synchronized(lock) {
		(values[key] as? JsonPrimitive)?.content?.toFloatOrNull() ?: defValue
	}

	override fun getBoolean(key: String, defValue: Boolean): Boolean = synchronized(lock) {
		when (val value = values[key] as? JsonPrimitive) {
			null -> defValue
			else -> value.content.toBooleanStrictOrNull() ?: defValue
		}
	}

	override fun contains(key: String): Boolean = synchronized(lock) { values.containsKey(key) }

	override fun edit(): SharedPreferences.Editor = Editor()

	override fun registerOnSharedPreferenceChangeListener(
		listener: SharedPreferences.OnSharedPreferenceChangeListener,
	) {
		listeners += listener
	}

	override fun unregisterOnSharedPreferenceChangeListener(
		listener: SharedPreferences.OnSharedPreferenceChangeListener,
	) {
		listeners -= listener
	}

	private fun write() {
		val snapshot = synchronized(lock) { JsonObject(LinkedHashMap(values)) }
		runCatching {
			file.parentFile?.mkdirs()
			val tmp = File(file.parentFile, "${file.name}.tmp")
			tmp.writeText(snapshot.toString())
			Files.move(
				tmp.toPath(),
				file.toPath(),
				StandardCopyOption.REPLACE_EXISTING,
				StandardCopyOption.ATOMIC_MOVE,
			)
		}.onFailure {
			// ATOMIC_MOVE is not supported on every filesystem; fall back to a plain replace.
			runCatching {
				file.parentFile?.mkdirs()
				file.writeText(snapshot.toString())
			}
		}
	}

	private fun notifyChanged(keys: Set<String>) {
		if (keys.isEmpty()) return
		keys.forEach { key ->
			listeners.forEach { it.onSharedPreferenceChanged(this, key) }
		}
	}

	private inner class Editor : SharedPreferences.Editor {

		private val changes = LinkedHashMap<String, JsonElement?>()
		private var clear = false

		override fun putString(key: String, value: String?): SharedPreferences.Editor = apply {
			changes[key] = value?.let(::JsonPrimitive)
		}

		override fun putStringSet(key: String, values: Set<String>?): SharedPreferences.Editor = apply {
			changes[key] = values?.let { set -> JsonArray(set.map(::JsonPrimitive)) }
		}

		override fun putInt(key: String, value: Int): SharedPreferences.Editor = apply {
			changes[key] = JsonPrimitive(value)
		}

		override fun putLong(key: String, value: Long): SharedPreferences.Editor = apply {
			changes[key] = JsonPrimitive(value)
		}

		override fun putFloat(key: String, value: Float): SharedPreferences.Editor = apply {
			changes[key] = JsonPrimitive(value)
		}

		override fun putBoolean(key: String, value: Boolean): SharedPreferences.Editor = apply {
			changes[key] = JsonPrimitive(value)
		}

		override fun remove(key: String): SharedPreferences.Editor = apply {
			changes[key] = null
		}

		override fun clear(): SharedPreferences.Editor = apply {
			clear = true
		}

		override fun commit(): Boolean {
			val changed = synchronized(lock) {
				val changedKeys = LinkedHashSet<String>()
				if (clear) {
					changedKeys.addAll(values.keys)
					values.clear()
				}
				changes.forEach { (key, value) ->
					if (value == null) {
						if (values.remove(key) != null) changedKeys += key
					} else {
						values[key] = value
						changedKeys += key
					}
				}
				changedKeys
			}
			write()
			notifyChanged(changed)
			return true
		}

		override fun apply() {
			commit()
		}
	}
}

private fun JsonElement.toAny(): Any = when (this) {
	is JsonPrimitive -> when {
		isString -> content
		content == "true" || content == "false" -> content.toBoolean()
		content.toIntOrNull() != null -> content.toInt()
		content.toLongOrNull() != null -> content.toLong()
		else -> content.toDoubleOrNull() ?: content
	}

	is JsonArray -> mapNotNullTo(LinkedHashSet()) { (it as? JsonPrimitive)?.takeIf(JsonPrimitive::isString)?.content }
	is JsonObject -> toString()
}
