package android.graphics.drawable

import android.graphics.Canvas
import android.graphics.ColorFilter
import android.graphics.PixelFormat
import android.graphics.Rect

abstract class Drawable {
    private val bounds = Rect()

    open fun draw(canvas: Canvas) {}

    fun setBounds(l: Int, t: Int, r: Int, b: Int) {
        bounds.set(l, t, r, b)
        onBoundsChange(bounds)
    }

    fun setBounds(r: Rect) = setBounds(r.left, r.top, r.right, r.bottom)

    fun getBounds(): Rect = bounds

    protected open fun onBoundsChange(bounds: Rect) {}

    open fun invalidateSelf() {}

    open fun setAlpha(alpha: Int) {}

    open fun setColorFilter(filter: ColorFilter?) {}

    open fun getOpacity(): Int = PixelFormat.TRANSLUCENT

    open fun getIntrinsicWidth(): Int = -1

    open fun getIntrinsicHeight(): Int = -1
}

open class ColorDrawable @JvmOverloads constructor(color: Int = 0) : Drawable()
