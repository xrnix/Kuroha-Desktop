package android.app

import android.content.Context
import android.view.Display

open class Presentation @JvmOverloads constructor(
    outerContext: Context,
    private val display: Display,
    theme: Int = 0,
) : Dialog(outerContext, theme) {
    open fun getDisplay(): Display = display
}
