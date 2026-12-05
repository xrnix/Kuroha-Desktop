package android.util

import java.util.regex.Pattern

open class DisplayMetrics {
    @JvmField var widthPixels: Int = 1080
    @JvmField var heightPixels: Int = 2340
    @JvmField var density: Float = 2.625f
    @JvmField var densityDpi: Int = 420
    @JvmField var scaledDensity: Float = 2.625f
    @JvmField var xdpi: Float = 420f
    @JvmField var ydpi: Float = 420f

    companion object {
        const val DENSITY_DEFAULT = 160
    }
}

object Patterns {
    @JvmField
    val EMAIL_ADDRESS: Pattern = Pattern.compile(
        "[a-zA-Z0-9\\+\\.\\_\\%\\-\\+]{1,256}\\@[a-zA-Z0-9][a-zA-Z0-9\\-]{0,64}(\\.[a-zA-Z0-9][a-zA-Z0-9\\-]{0,25})+",
    )

    @JvmField
    val WEB_URL: Pattern = Pattern.compile("(?i)\\b(?:https?://|www\\.)[^\\s<>\"]+")

    @JvmField
    val DOMAIN_NAME: Pattern = Pattern.compile("(?i)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\\.)+[a-z]{2,63}")
}
