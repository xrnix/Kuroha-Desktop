package android.widget

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.text.Editable
import android.text.EditableText
import android.text.TextWatcher
import android.text.method.MovementMethod
import android.text.method.TransformationMethod
import android.view.View
import android.view.ViewGroup

open class TextView @JvmOverloads constructor(
    context: Context? = null,
) : View(context) {
    private var error: CharSequence? = null
    private var hint: CharSequence? = null
    private val editableText = EditableText("")
    private val watchers = ArrayList<TextWatcher>()
    private var inputType: Int = 1
    private var textColor: Int = 0xFF000000.toInt()
    private var maxLines: Int = Int.MAX_VALUE
    private var transformationMethod: TransformationMethod? = null

    open fun addTextChangedListener(watcher: TextWatcher) { watchers.add(watcher) }
    open fun removeTextChangedListener(watcher: TextWatcher) { watchers.remove(watcher) }
    open fun getError(): CharSequence? = error
    open fun setError(error: CharSequence?) { this.error = error }
    open fun getText(): Editable = editableText

    open fun setText(s: CharSequence?) {
        val before = editableText.toString()
        val after = s?.toString().orEmpty()
        for (w in watchers) w.beforeTextChanged(before, 0, before.length, after.length)
        editableText.clear()
        editableText.append(after)
        for (w in watchers) w.onTextChanged(after, 0, before.length, after.length)
        for (w in watchers) w.afterTextChanged(editableText)
    }

    open fun setText(resId: Int) {}
    open fun append(s: CharSequence?) = setText(editableText.toString() + s)
    open fun length(): Int = editableText.length
    open fun setHint(hint: CharSequence?) { this.hint = hint }
    open fun setHint(resId: Int) {}
    open fun getHint(): CharSequence? = hint
    open fun setInputType(type: Int) { inputType = type }
    open fun getInputType(): Int = inputType
    open fun setSingleLine() { maxLines = 1 }
    open fun setSingleLine(single: Boolean) { maxLines = if (single) 1 else Int.MAX_VALUE }
    open fun setMaxLines(lines: Int) { maxLines = lines }
    open fun setLines(lines: Int) { maxLines = lines }
    open fun getMaxLines(): Int = maxLines
    open fun setHorizontallyScrolling(whether: Boolean) {}
    open fun setTextColor(color: Int) { textColor = color }
    open fun getCurrentTextColor(): Int = textColor
    open fun setTextSize(size: Float) {}
    open fun setTextSize(unit: Int, size: Float) {}
    open fun setGravity(gravity: Int) {}
    open fun setTypeface(tf: Typeface?) {}
    open fun setTransformationMethod(m: TransformationMethod?) { transformationMethod = m }
    open fun getTransformationMethod(): TransformationMethod? = transformationMethod
    open fun setMovementMethod(m: MovementMethod?) {}
    open fun setLinksClickable(clickable: Boolean) {}
    open fun setTextIsSelectable(selectable: Boolean) {}
    open fun setImeOptions(options: Int) {}
}

open class Button(context: Context?) : TextView(context)

open class EditText(context: Context?) : TextView(context) {
    open fun setSelection(index: Int) {}
    open fun setSelection(start: Int, stop: Int) {}
    open fun selectAll() {}
}

open class FrameLayout(context: Context?) : ViewGroup(context) {
    open class LayoutParams @JvmOverloads constructor(
        width: Int,
        height: Int,
        @JvmField var gravity: Int = -1,
    ) : MarginLayoutParams(width, height)
}

open class ImageView(context: Context?) : View(context) {
    private var drawable: Drawable? = null
    private var bitmap: Bitmap? = null

    open fun setImageDrawable(d: Drawable?) { drawable = d }
    open fun getDrawable(): Drawable? = drawable
    open fun setImageBitmap(b: Bitmap?) { bitmap = b }
    open fun setImageResource(resId: Int) {}
    open fun setScaleType(type: Any?) {}
    open fun setAdjustViewBounds(adjust: Boolean) {}
}

open class Toast private constructor(private var text: CharSequence?) {
    fun setText(s: CharSequence?) { text = s }
    fun show() { System.err.println("toast: $text") }
    fun cancel() {}

    companion object {
        const val LENGTH_SHORT = 0
        const val LENGTH_LONG = 1

        @JvmStatic
        fun makeText(context: Context?, text: CharSequence?, duration: Int): Toast = Toast(text)

        @JvmStatic
        fun makeText(context: Context?, resId: Int, duration: Int): Toast = Toast("")
    }
}
