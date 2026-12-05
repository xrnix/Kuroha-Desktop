package android.os

/**
 * Desktop build metadata. Extensions branch on `Build.VERSION.SDK_INT` and manufacturer, so report a
 * modern Android API level while keeping the values explicit and stable.
 */
class Build private constructor() {

	class VERSION private constructor() {
		companion object {
			@JvmField
			val SDK_INT: Int = 34

			@JvmField
			val RELEASE: String = "14"

			@JvmField
			val CODENAME: String = "REL"

			@JvmField
			val INCREMENTAL: String = "kuroha-desktop"

			@JvmField
			val PREVIEW_SDK_INT: Int = 0
		}
	}

	class VERSION_CODES private constructor() {
		companion object {
			@JvmField val BASE = 1
			@JvmField val DONUT = 4
			@JvmField val ECLAIR = 5
			@JvmField val FROYO = 8
			@JvmField val GINGERBREAD = 9
			@JvmField val HONEYCOMB = 11
			@JvmField val ICE_CREAM_SANDWICH = 14
			@JvmField val JELLY_BEAN = 16
			@JvmField val KITKAT = 19
			@JvmField val LOLLIPOP = 21
			@JvmField val M = 23
			@JvmField val N = 24
			@JvmField val O = 26
			@JvmField val P = 28
			@JvmField val Q = 29
			@JvmField val R = 30
			@JvmField val S = 31
			@JvmField val TIRAMISU = 33
			@JvmField val UPSIDE_DOWN_CAKE = 34
		}
	}

	companion object {
		@JvmField val ID: String = "kuroha-desktop"
		@JvmField val MANUFACTURER: String = "Kuroha"
		@JvmField val BRAND: String = "Kuroha"
		@JvmField val MODEL: String = "Desktop"
		@JvmField val DEVICE: String = "desktop"
		@JvmField val PRODUCT: String = "kuroha"
		@JvmField val HARDWARE: String = "desktop"
		@JvmField val FINGERPRINT: String = "Kuroha/desktop/desktop:14/REL/kuroha:user/release-keys"
	}
}
