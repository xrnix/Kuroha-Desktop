package android.content

import android.net.Uri
import android.os.Bundle

/** Minimal `android.content.Intent`, used by extension deep-link/share helpers. */
open class Intent {

	var action: String? = null
	var data: Uri? = null
	var flags: Int = 0
	private var extras: Bundle? = null

	constructor()

	constructor(action: String?) {
		this.action = action
	}

	constructor(action: String?, uri: Uri?) {
		this.action = action
		this.data = uri
	}

	constructor(context: Context?, cls: Class<*>?) {
		// No component model on desktop; keep the constructor for linkage.
	}

	fun setAction(action: String?): Intent = apply { this.action = action }

	fun setData(data: Uri?): Intent = apply { this.data = data }

	fun setDataAndType(data: Uri?, type: String?): Intent = apply { this.data = data }

	fun addFlags(flags: Int): Intent = apply { this.flags = this.flags or flags }

	fun setFlags(flags: Int): Intent = apply { this.flags = flags }

	fun putExtra(name: String, value: String?): Intent = apply { extras().putString(name, value) }

	fun putExtra(name: String, value: Int): Intent = apply { extras().putInt(name, value) }

	fun putExtra(name: String, value: Long): Intent = apply { extras().putLong(name, value) }

	fun putExtra(name: String, value: Boolean): Intent = apply { extras().putBoolean(name, value) }

	fun putExtra(name: String, value: CharSequence?): Intent = apply { extras().putCharSequence(name, value) }

	fun putExtras(bundle: Bundle?): Intent = apply {
		if (bundle != null) extras().putAll(bundle)
	}

	fun getExtras(): Bundle? = extras

	fun hasExtra(name: String): Boolean = extras?.containsKey(name) == true

	fun getStringExtra(name: String): String? = extras?.getString(name)

	fun getIntExtra(name: String, defaultValue: Int): Int = extras?.getInt(name, defaultValue) ?: defaultValue

	fun getLongExtra(name: String, defaultValue: Long): Long = extras?.getLong(name, defaultValue) ?: defaultValue

	fun getBooleanExtra(name: String, defaultValue: Boolean): Boolean =
		extras?.getBoolean(name, defaultValue) ?: defaultValue

	private fun extras(): Bundle = extras ?: Bundle().also { extras = it }

	companion object {
		const val ACTION_VIEW = "android.intent.action.VIEW"
		const val ACTION_SEND = "android.intent.action.SEND"
		const val ACTION_MAIN = "android.intent.action.MAIN"
		const val CATEGORY_DEFAULT = "android.intent.category.DEFAULT"
		const val CATEGORY_BROWSABLE = "android.intent.category.BROWSABLE"
		const val FLAG_ACTIVITY_NEW_TASK = 0x10000000
		const val FLAG_ACTIVITY_CLEAR_TOP = 0x04000000
		const val EXTRA_TEXT = "android.intent.extra.TEXT"
	}
}
