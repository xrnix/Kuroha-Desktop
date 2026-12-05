package io.kuroha.bridge

import android.app.Application
import android.content.Context
import android.content.SharedPreferences
import androidx.preference.EditTextPreference
import androidx.preference.ListPreference
import androidx.preference.MultiSelectListPreference
import androidx.preference.Preference
import androidx.preference.PreferenceGroup
import androidx.preference.PreferenceScreen
import androidx.preference.TwoStatePreference
import eu.kanade.tachiyomi.source.ConfigurableSource
import eu.kanade.tachiyomi.source.Source
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

private fun prefsFor(source: Source): SharedPreferences =
    Application().getSharedPreferences("source_${source.id}", Context.MODE_PRIVATE)

private fun collectVisiblePrefs(source: Source): List<Preference> {
    val configurable = source as? ConfigurableSource ?: return emptyList()
    val root = PreferenceScreen(Application())
    configurable.setupPreferenceScreen(root)
    val items = mutableListOf<Preference>()
    fun walk(group: PreferenceGroup) {
        for (child in group.preferencesList) {
            if (child is PreferenceGroup) {
                walk(child)
            } else if (child.key != null && child.isVisible) {
                items += child
            }
        }
    }
    walk(root)
    return items
}

private fun CharSequenceArrayToJson(items: Array<out CharSequence>): JsonArray =
    JsonArray(items.map { JsonPrimitive(it.toString()) })

private fun encodePref(pref: Preference, store: SharedPreferences): JsonObject {
    val k = pref.key ?: ""
    val def = pref.defaultValue
    return buildJsonObject {
        put("key", k)
        put("title", pref.title?.toString() ?: k)
        put("summary", pref.summary?.toString() ?: "")
        put("enabled", pref.isEnabled)
        when (pref) {
            is TwoStatePreference -> {
                put("type", "switch")
                put("value", store.getBoolean(k, def as? Boolean ?: pref.isChecked))
                pref.summaryOn?.let { put("summaryOn", it.toString()) }
                pref.summaryOff?.let { put("summaryOff", it.toString()) }
            }
            is ListPreference -> {
                put("type", "list")
                put("entries", CharSequenceArrayToJson(pref.getEntries()))
                put("values", CharSequenceArrayToJson(pref.getEntryValues()))
                put("value", store.getString(k, def as? String ?: pref.getValue()) ?: "")
            }
            is MultiSelectListPreference -> {
                put("type", "multi")
                put("entries", CharSequenceArrayToJson(pref.getEntries()))
                put("values", CharSequenceArrayToJson(pref.getEntryValues()))
                @Suppress("UNCHECKED_CAST")
                val vals = store.getStringSet(k, def as? Set<String> ?: pref.getValues()).orEmpty()
                put("value", JsonArray(vals.map(::JsonPrimitive)))
            }
            is EditTextPreference -> {
                put("type", "text")
                put("value", store.getString(k, def as? String ?: pref.getText()) ?: "")
                pref.dialogMessage?.let { put("message", it.toString()) }
            }
            else -> put("type", "info")
        }
    }
}

fun buildPrefList(source: Source): JsonElement {
    val store = prefsFor(source)
    return JsonArray(collectVisiblePrefs(source).map { encodePref(it, store) })
}

fun applyPrefValue(source: Source, key: String, value: JsonElement): JsonElement {
    val target = collectVisiblePrefs(source).firstOrNull { it.key == key }
        ?: throw IllegalArgumentException("unknown preference key: $key")

    val nextVal: Any = when (target) {
        is TwoStatePreference -> value.jsonPrimitive.booleanOrNull
            ?: throw IllegalArgumentException("boolean expected for $key")
        is MultiSelectListPreference -> value.jsonArray.map { it.jsonPrimitive.content }.toSet()
        else -> if (value is JsonNull) "" else value.jsonPrimitive.content
    }

    if (target.getOnPreferenceChangeListener()?.onPreferenceChange(target, nextVal) == false) {
        return JsonPrimitive(false)
    }

    val editor = prefsFor(source).edit()
    @Suppress("UNCHECKED_CAST")
    when (nextVal) {
        is Boolean -> editor.putBoolean(key, nextVal)
        is Set<*> -> editor.putStringSet(key, nextVal as Set<String>)
        else -> editor.putString(key, nextVal.toString())
    }
    editor.apply()
    return JsonPrimitive(true)
}
