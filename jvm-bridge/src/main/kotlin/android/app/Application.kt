package android.app

import android.content.ContextWrapper

/**
 * Desktop `Application`. Extensions fetch this from Injekt to reach preferences, so the runtime
 * registers a real instance before any extension class is loaded.
 */
open class Application : ContextWrapper() {

	open fun onCreate() = Unit

	open fun onTerminate() = Unit
}
