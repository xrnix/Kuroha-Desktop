package android.app

import android.content.ContextWrapper
import android.content.Intent

/** Minimal `android.app.Activity`; extensions only reach it through deep-link helpers. */
open class Activity : ContextWrapper() {

	var intent: Intent = Intent()

	open fun onCreate(savedInstanceState: android.os.Bundle?) = Unit

	open fun onResume() = Unit

	open fun onPause() = Unit

	open fun onDestroy() = Unit

	open fun finish() = Unit

	open fun isFinishing(): Boolean = true

	fun runOnUiThread(action: Runnable) {
		action.run()
	}

	open fun startActivity(intent: Intent?) = Unit

	open fun startActivityForResult(intent: Intent?, requestCode: Int) = Unit

	companion object {
		const val RESULT_OK = -1
		const val RESULT_CANCELED = 0
		const val RESULT_FIRST_USER = 1
	}
}
