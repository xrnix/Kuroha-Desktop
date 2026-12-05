package android.view

import android.content.Context
import android.content.res.Resources
import android.graphics.drawable.Drawable

open class Display {
    open fun getDisplayId(): Int = 1
}

object InputDevice {
    const val SOURCE_TOUCHSCREEN = 0x00001002
    const val SOURCE_MOUSE = 0x00002002
}

class Surface {
    fun release() {}
}

interface ViewParent {
    fun getParent(): ViewParent?
}

class MotionEvent private constructor(
    private val downTime: Long,
    private val eventTime: Long,
    private val action: Int,
    private val x: Float,
    private val y: Float,
    private val source: Int,
) {
    fun getAction(): Int = action
    fun getActionMasked(): Int = action and 0xFF
    fun getX(): Float = x
    fun getY(): Float = y
    fun getRawX(): Float = x
    fun getRawY(): Float = y
    fun getDownTime(): Long = downTime
    fun getEventTime(): Long = eventTime
    fun getSource(): Int = source
    fun getPointerCount(): Int = 1
    fun setSource(source: Int) {}
    fun recycle() {}

    class PointerProperties {
        @JvmField var id: Int = 0
        @JvmField var toolType: Int = 0
    }

    class PointerCoords {
        @JvmField var x: Float = 0f
        @JvmField var y: Float = 0f
        @JvmField var pressure: Float = 0f
        @JvmField var size: Float = 0f
        @JvmField var touchMajor: Float = 0f
        @JvmField var touchMinor: Float = 0f
        @JvmField var toolMajor: Float = 0f
        @JvmField var toolMinor: Float = 0f
        @JvmField var orientation: Float = 0f
    }

    companion object {
        const val ACTION_DOWN = 0
        const val ACTION_UP = 1
        const val ACTION_MOVE = 2
        const val ACTION_CANCEL = 3
        const val TOOL_TYPE_FINGER = 1

        @JvmStatic
        fun obtain(
            downTime: Long,
            eventTime: Long,
            action: Int,
            pointerCount: Int,
            props: Array<PointerProperties>?,
            coords: Array<PointerCoords>,
            metaState: Int,
            buttonState: Int,
            xPrecision: Float,
            yPrecision: Float,
            deviceId: Int,
            edgeFlags: Int,
            source: Int,
            flags: Int,
        ): MotionEvent {
            val first = coords.firstOrNull() ?: PointerCoords()
            return MotionEvent(downTime, eventTime, action, first.x, first.y, source)
        }

        @JvmStatic
        fun obtain(
            downTime: Long,
            eventTime: Long,
            action: Int,
            x: Float,
            y: Float,
            metaState: Int,
        ): MotionEvent = MotionEvent(downTime, eventTime, action, x, y, InputDevice.SOURCE_TOUCHSCREEN)
    }
}

open class View @JvmOverloads constructor(
    @JvmField protected val mContext: Context? = null,
) {
    @JvmField internal var parent: ViewParent? = null
    private var layoutParams: ViewGroup.LayoutParams? = null
    private var left: Int = 0
    private var top: Int = 0
    private var right: Int = 0
    private var bottom: Int = 0
    private var measuredWidth: Int = 0
    private var measuredHeight: Int = 0
    private var visibility: Int = VISIBLE
    private var translationX: Float = 0f
    private var translationY: Float = 0f
    private var paddingLeft: Int = 0
    private var paddingTop: Int = 0
    private var paddingRight: Int = 0
    private var paddingBottom: Int = 0
    private var contentDescription: CharSequence? = null
    private var clickListener: OnClickListener? = null

    open fun getContext(): Context? = mContext
    open fun getResources(): Resources = mContext?.resources ?: Resources.getSystem()
    open fun findViewById(id: Int): View? = null
    open fun getRootView(): View = this
    open fun setEnabled(enabled: Boolean) {}
    fun getParent(): ViewParent? = parent

    open fun setLayoutParams(params: ViewGroup.LayoutParams?) { layoutParams = params }
    open fun getLayoutParams(): ViewGroup.LayoutParams? = layoutParams

    fun measure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        measuredWidth = MeasureSpec.getSize(widthMeasureSpec)
        measuredHeight = MeasureSpec.getSize(heightMeasureSpec)
        onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    protected open fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {}
    fun getMeasuredWidth(): Int = measuredWidth
    fun getMeasuredHeight(): Int = measuredHeight

    open fun layout(l: Int, t: Int, r: Int, b: Int) {
        left = l
        top = t
        right = r
        bottom = b
        onSizeChanged(r - l, b - t)
    }

    protected open fun onSizeChanged(width: Int, height: Int) {}
    fun getWidth(): Int = right - left
    fun getHeight(): Int = bottom - top
    fun getLeft(): Int = left
    fun getTop(): Int = top

    open fun setTranslationX(x: Float) { translationX = x }
    open fun setTranslationY(y: Float) { translationY = y }
    open fun getTranslationX(): Float = translationX
    open fun getTranslationY(): Float = translationY
    open fun setBackgroundColor(color: Int) {}
    open fun setVisibility(v: Int) { visibility = v }
    open fun getVisibility(): Int = visibility
    open fun setAlpha(alpha: Float) {}
    open fun setFocusable(focusable: Boolean) {}
    open fun setFocusableInTouchMode(focusable: Boolean) {}
    open fun requestFocus(): Boolean = false
    open fun isAttachedToWindow(): Boolean = false
    open fun dispatchWindowVisibilityChanged(visibility: Int) {}
    open fun dispatchTouchEvent(event: MotionEvent): Boolean = false
    open fun onTouchEvent(event: MotionEvent): Boolean = false
    open fun post(action: Runnable): Boolean = false
    open fun postDelayed(action: Runnable, delayMillis: Long): Boolean = false
    open fun invalidate() {}

    open fun setPadding(l: Int, t: Int, r: Int, b: Int) {
        paddingLeft = l
        paddingTop = t
        paddingRight = r
        paddingBottom = b
    }

    open fun setPaddingRelative(start: Int, t: Int, end: Int, b: Int) = setPadding(start, t, end, b)
    open fun getPaddingLeft(): Int = paddingLeft
    open fun getPaddingTop(): Int = paddingTop
    open fun getPaddingRight(): Int = paddingRight
    open fun getPaddingBottom(): Int = paddingBottom
    open fun getPaddingStart(): Int = paddingLeft
    open fun getPaddingEnd(): Int = paddingRight
    open fun setContentDescription(d: CharSequence?) { contentDescription = d }
    open fun getContentDescription(): CharSequence? = contentDescription
    open fun setImportantForAccessibility(mode: Int) {}
    open fun setHorizontalScrollBarEnabled(enabled: Boolean) {}
    open fun setVerticalScrollBarEnabled(enabled: Boolean) {}
    open fun setId(id: Int) {}
    open fun setMinimumHeight(h: Int) {}
    open fun setMinimumWidth(w: Int) {}
    open fun setOnClickListener(l: OnClickListener?) { clickListener = l }

    open fun performClick(): Boolean {
        val listener = clickListener ?: return false
        listener.onClick(this)
        return true
    }

    open fun requestLayout() {}

    fun interface OnClickListener {
        fun onClick(v: View)
    }

    object MeasureSpec {
        const val UNSPECIFIED = 0
        const val EXACTLY = 1 shl 30
        const val AT_MOST = 2 shl 30
        private const val MODE_MASK = 3 shl 30

        @JvmStatic
        fun makeMeasureSpec(size: Int, mode: Int): Int = (size and MODE_MASK.inv()) or (mode and MODE_MASK)

        @JvmStatic
        fun getMode(spec: Int): Int = spec and MODE_MASK

        @JvmStatic
        fun getSize(spec: Int): Int = spec and MODE_MASK.inv()
    }

    companion object {
        const val VISIBLE = 0
        const val INVISIBLE = 4
        const val GONE = 8
    }
}

open class ViewGroup @JvmOverloads constructor(
    context: Context? = null,
) : View(context), ViewParent {
    private val children = ArrayList<View>()
    private var hierarchyListener: OnHierarchyChangeListener? = null

    open fun addView(child: View) = addView(child, child.getLayoutParams())

    open fun addView(child: View, params: LayoutParams?) {
        val existingParent = child.parent
        if (existingParent is ViewGroup && existingParent !== this) {
            existingParent.removeView(child)
        }
        if (params != null) child.setLayoutParams(params)
        child.parent = this
        children.add(child)
        hierarchyListener?.onChildViewAdded(this, child)
    }

    open fun addView(child: View, width: Int, height: Int) =
        addView(child, LayoutParams(width, height))

    open fun removeView(child: View) {
        if (!children.remove(child)) return
        child.parent = null
        hierarchyListener?.onChildViewRemoved(this, child)
    }

    open fun removeAllViews() {
        for (v in children.toList()) {
            removeView(v)
        }
    }

    open fun getChildCount(): Int = children.size

    open fun getChildAt(index: Int): View = children[index]

    open fun setOnHierarchyChangeListener(listener: OnHierarchyChangeListener?) {
        hierarchyListener = listener
    }

    interface OnHierarchyChangeListener {
        fun onChildViewAdded(parent: View, child: View)
        fun onChildViewRemoved(parent: View, child: View)
    }

    open class LayoutParams {
        @JvmField var width: Int
        @JvmField var height: Int

        constructor(width: Int, height: Int) {
            this.width = width
            this.height = height
        }

        constructor(source: LayoutParams) : this(source.width, source.height)

        companion object {
            const val MATCH_PARENT = -1
            const val FILL_PARENT = -1
            const val WRAP_CONTENT = -2
        }
    }

    open class MarginLayoutParams(width: Int, height: Int) : LayoutParams(width, height) {
        @JvmField var leftMargin: Int = 0
        @JvmField var topMargin: Int = 0
        @JvmField var rightMargin: Int = 0
        @JvmField var bottomMargin: Int = 0

        fun setMargins(l: Int, t: Int, r: Int, b: Int) {
            leftMargin = l
            topMargin = t
            rightMargin = r
            bottomMargin = b
        }

        fun setMarginStart(start: Int) { leftMargin = start }
        fun setMarginEnd(end: Int) { rightMargin = end }
        fun getMarginStart(): Int = leftMargin
        fun getMarginEnd(): Int = rightMargin
    }
}

interface WindowManager {
    open class LayoutParams : ViewGroup.LayoutParams {
        @JvmField var alpha: Float = 1f
        @JvmField var dimAmount: Float = 1f
        @JvmField var flags: Int = 0
        @JvmField var gravity: Int = 0
        @JvmField var x: Int = 0
        @JvmField var y: Int = 0
        @JvmField var type: Int = 0
        @JvmField var softInputMode: Int = 0

        constructor() : super(MATCH_PARENT, MATCH_PARENT)
        constructor(type: Int) : this() {
            this.type = type
        }

        companion object {
            const val FLAG_NOT_FOCUSABLE = 8
            const val FLAG_NOT_TOUCHABLE = 16
            const val FLAG_DIM_BEHIND = 2
            const val FLAG_SECURE = 8192
        }
    }
}

open class Window {
    private var attributes = WindowManager.LayoutParams()

    open fun addFlags(flags: Int) {}
    open fun clearFlags(flags: Int) {}
    open fun setFlags(flags: Int, mask: Int) {}
    open fun setBackgroundDrawable(drawable: Drawable?) {}
    open fun setDimAmount(amount: Float) {}
    open fun setLayout(width: Int, height: Int) {}
    open fun setGravity(gravity: Int) {}
    open fun getAttributes(): WindowManager.LayoutParams = attributes
    open fun setAttributes(a: WindowManager.LayoutParams) { attributes = a }
    open fun setSoftInputMode(mode: Int) {}
    open fun getDecorView(): View = View()
}
