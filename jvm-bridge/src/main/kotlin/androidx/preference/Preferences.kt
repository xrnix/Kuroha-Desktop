package androidx.preference

import android.content.Context
import android.widget.EditText

abstract class DialogPreference @JvmOverloads constructor(
	context: Context? = null,
) : Preference(context) {

	var dialogTitle: CharSequence? = null
	var dialogMessage: CharSequence? = null
}

open class EditTextPreference @JvmOverloads constructor(
	context: Context? = null,
) : DialogPreference(context) {

	private var textValue: String? = null
	private var onBindEditTextListener: OnBindEditTextListener? = null

	fun getText(): String? {
		val key = key
		val store = store
		return if (key != null && store != null) {
			store.getString(key, defaultValue as? String)
		} else {
			textValue ?: defaultValue as? String
		}
	}

	fun setText(text: String?) {
		textValue = text
		persistString(text)
	}

	override fun onAttachedToStore(store: android.content.SharedPreferences) {
		val key = key ?: return
		val value = textValue ?: return
		if (!store.contains(key)) {
			store.edit().putString(key, value).apply()
		}
	}

	fun setOnBindEditTextListener(listener: OnBindEditTextListener?) {
		onBindEditTextListener = listener
	}

	internal fun getOnBindEditTextListener(): OnBindEditTextListener? = onBindEditTextListener

	fun bindEditText(editText: EditText) {
		editText.setText(getText())
		onBindEditTextListener?.onBindEditText(editText)
	}

	fun interface OnBindEditTextListener {
		fun onBindEditText(editText: EditText?)
	}
}

open class ListPreference @JvmOverloads constructor(
	context: Context? = null,
) : Preference(context) {

	private var entriesValue: Array<out CharSequence> = emptyArray()
	private var entryValuesValue: Array<out CharSequence> = emptyArray()
	private var valueValue: String? = null

	fun setEntries(entries: Array<out CharSequence>?) {
		entriesValue = entries ?: emptyArray()
	}

	fun getEntries(): Array<out CharSequence> = entriesValue

	fun setEntryValues(entryValues: Array<out CharSequence>?) {
		entryValuesValue = entryValues ?: emptyArray()
	}

	fun getEntryValues(): Array<out CharSequence> = entryValuesValue

	fun getValue(): String? {
		val key = key
		val store = store
		if (key != null && store != null) {
			store.getString(key, defaultValue as? String)?.let { return it }
		}
		return valueValue ?: defaultValue as? String ?: entryValuesValue.firstOrNull()?.toString()
	}

	fun setValue(value: String?) {
		valueValue = value
		persistString(value)
	}

	fun findIndexOfValue(value: String?): Int =
		entryValuesValue.indexOfFirst { it.toString() == value }

	fun setValueIndex(index: Int) {
		if (index in entryValuesValue.indices) {
			setValue(entryValuesValue[index].toString())
		}
	}

	override fun onAttachedToStore(store: android.content.SharedPreferences) {
		// Seed the store so a UI render shows the effective value even before the user edits it.
		val key = key ?: return
		val value = valueValue ?: return
		if (!store.contains(key)) {
			store.edit().putString(key, value).apply()
		}
	}
}

open class MultiSelectListPreference @JvmOverloads constructor(
	context: Context? = null,
) : DialogPreference(context) {

	private var entriesValue: Array<out CharSequence> = emptyArray()
	private var entryValuesValue: Array<out CharSequence> = emptyArray()
	private var valuesValue: Set<String> = emptySet()

	fun setEntries(entries: Array<out CharSequence>?) {
		entriesValue = entries ?: emptyArray()
	}

	fun getEntries(): Array<out CharSequence> = entriesValue

	fun setEntryValues(entryValues: Array<out CharSequence>?) {
		entryValuesValue = entryValues ?: emptyArray()
	}

	fun getEntryValues(): Array<out CharSequence> = entryValuesValue

	fun getValues(): Set<String> {
		val key = key
		val store = store
		if (key != null && store != null) {
			store.getStringSet(key, defaultValue as? Set<String> ?: valuesValue)?.let { return it }
		}
		return valuesValue
	}

	fun setValues(values: Set<String>?) {
		valuesValue = values.orEmpty()
		persistStringSet(values)
	}

	fun findIndexOfValue(value: String?): Int =
		entryValuesValue.indexOfFirst { it.toString() == value }
}

open class TwoStatePreference @JvmOverloads constructor(
	context: Context? = null,
) : Preference(context) {

	var isChecked: Boolean = false
		set(value) {
			field = value
			persistBoolean(value)
		}

	var summaryOn: CharSequence? = null
	var summaryOff: CharSequence? = null
	var disableDependentsState: Boolean = false

	override fun onAttachedToStore(store: android.content.SharedPreferences) {
		val key = key ?: return
		isChecked = store.getBoolean(key, defaultValue as? Boolean ?: isChecked)
	}
}

open class CheckBoxPreference @JvmOverloads constructor(
	context: Context? = null,
) : TwoStatePreference(context)

open class SwitchPreferenceCompat @JvmOverloads constructor(
	context: Context? = null,
) : TwoStatePreference(context)

open class SwitchPreference @JvmOverloads constructor(
	context: Context? = null,
) : TwoStatePreference(context)

open class SeekBarPreference @JvmOverloads constructor(
	context: Context? = null,
) : Preference(context) {

	var value: Int = 0
	var min: Int = 0
	var max: Int = 100
	var showSeekBarValue: Boolean = true

	override fun onAttachedToStore(store: android.content.SharedPreferences) {
		val key = key ?: return
		value = store.getInt(key, defaultValue as? Int ?: value)
	}

	fun setSeekBarValue(value: Int) {
		this.value = value
		persistInt(value)
	}
}

open class PreferenceCategory @JvmOverloads constructor(
	context: Context? = null,
) : PreferenceGroup(context)
