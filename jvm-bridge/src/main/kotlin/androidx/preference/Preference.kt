package androidx.preference

import android.content.Context
import android.content.SharedPreferences

/**
 * Declarative desktop implementation of `androidx.preference.Preference`.
 *
 * Extensions build a preference tree exactly as on Android. Instead of rendering Android widgets,
 * each node binds itself to the extension's [SharedPreferences]; the UI layer can later walk the
 * tree through [PreferenceScreen.preferences] / [org.koitharu.kotatsu.mihon.compat.preferences.toDescriptors].
 */
open class Preference @JvmOverloads constructor(
	private val context: Context? = null,
) {

	var key: String? = null
	var title: CharSequence? = null
	var summary: CharSequence? = null
	var isEnabled: Boolean = true
	var isVisible: Boolean = true
	var defaultValue: Any? = null

	private var changeListener: OnPreferenceChangeListener? = null
	private var clickListener: OnPreferenceClickListener? = null

	internal var store: SharedPreferences? = null
		private set

	fun getContext(): Context? = context

	fun setOnPreferenceChangeListener(listener: OnPreferenceChangeListener?) {
		changeListener = listener
	}

	fun getOnPreferenceChangeListener(): OnPreferenceChangeListener? = changeListener

	fun setOnPreferenceClickListener(listener: OnPreferenceClickListener?) {
		clickListener = listener
	}

	fun getOnPreferenceClickListener(): OnPreferenceClickListener? = clickListener

	fun performClick(): Boolean {
		val listener = clickListener ?: return false
		return listener.onPreferenceClick(this)
	}

	internal open fun attachTo(store: SharedPreferences) {
		this.store = store
		onAttachedToStore(store)
	}

	protected open fun onAttachedToStore(store: SharedPreferences) = Unit

	protected fun notifyChanged(newValue: Any?): Boolean {
		val listener = changeListener ?: return true
		return listener.onPreferenceChange(this, newValue)
	}

	protected fun persistString(value: String?) {
		val key = key ?: return
		val store = store ?: return
		if (!notifyChanged(value)) return
		store.edit().putString(key, value).apply()
	}

	protected fun persistBoolean(value: Boolean) {
		val key = key ?: return
		val store = store ?: return
		if (!notifyChanged(value)) return
		store.edit().putBoolean(key, value).apply()
	}

	protected fun persistInt(value: Int) {
		val key = key ?: return
		val store = store ?: return
		if (!notifyChanged(value)) return
		store.edit().putInt(key, value).apply()
	}

	protected fun persistStringSet(value: Set<String>?) {
		val key = key ?: return
		val store = store ?: return
		if (!notifyChanged(value)) return
		store.edit().putStringSet(key, value).apply()
	}

	protected fun readString(default: String? = null): String? {
		val key = key ?: return defaultValue as? String ?: default
		val store = store ?: return defaultValue as? String ?: default
		return store.getString(key, defaultValue as? String ?: default)
	}

	protected fun readBoolean(default: Boolean = false): Boolean {
		val key = key ?: return defaultValue as? Boolean ?: default
		val store = store ?: return defaultValue as? Boolean ?: default
		return store.getBoolean(key, defaultValue as? Boolean ?: default)
	}

	protected fun readInt(default: Int = 0): Int {
		val key = key ?: return defaultValue as? Int ?: default
		val store = store ?: return defaultValue as? Int ?: default
		return store.getInt(key, defaultValue as? Int ?: default)
	}

	protected fun readStringSet(default: Set<String> = emptySet()): Set<String> {
		val key = key ?: return defaultValue as? Set<String> ?: default
		val store = store ?: return defaultValue as? Set<String> ?: default
		return store.getStringSet(key, defaultValue as? Set<String> ?: default) ?: default
	}

	fun interface OnPreferenceChangeListener {
		fun onPreferenceChange(preference: Preference?, newValue: Any?): Boolean
	}

	fun interface OnPreferenceClickListener {
		fun onPreferenceClick(preference: Preference?): Boolean
	}
}

open class PreferenceGroup @JvmOverloads constructor(
	context: Context? = null,
) : Preference(context) {

	private val preferences = ArrayList<Preference>()

	open fun addPreference(preference: Preference): Boolean {
		if (preferences.contains(preference)) return false
		preferences += preference
		store?.let(preference::attachTo)
		return true
	}

	open fun removePreference(preference: Preference): Boolean = preferences.remove(preference)

	open fun removeAll() = preferences.clear()

	open fun getPreferenceCount(): Int = preferences.size

	open fun getPreference(index: Int): Preference = preferences[index]

	open fun findPreference(key: CharSequence?): Preference? =
		preferences.firstOrNull { it.key == key?.toString() }

	open fun isOrderingAsAdded(): Boolean = true

	open fun setOrderingAsAdded(orderingAsAdded: Boolean) = Unit

	val preferencesList: List<Preference>
		get() = preferences

	override fun attachTo(store: SharedPreferences) {
		super.attachTo(store)
		preferences.forEach { it.attachTo(store) }
	}
}

open class PreferenceScreen @JvmOverloads constructor(
	context: Context? = null,
) : PreferenceGroup(context) {

	val preferences: List<Preference>
		get() = preferencesList
}
