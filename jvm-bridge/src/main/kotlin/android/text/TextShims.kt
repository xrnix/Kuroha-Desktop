package android.text

import android.graphics.Canvas
import android.graphics.Paint
import java.text.BreakIterator
import java.util.Locale

class EditableText(initial: CharSequence?) : SpannableStringBuilder(initial ?: "")

abstract class Layout {
    enum class Alignment { ALIGN_NORMAL, ALIGN_OPPOSITE, ALIGN_CENTER }

    abstract fun getLineCount(): Int
    abstract fun getHeight(): Int
    abstract fun getWidth(): Int
    abstract fun draw(canvas: Canvas)

    companion object {
        const val BREAK_STRATEGY_SIMPLE = 0
        const val BREAK_STRATEGY_HIGH_QUALITY = 1
        const val BREAK_STRATEGY_BALANCED = 2
        const val HYPHENATION_FREQUENCY_NONE = 0
        const val HYPHENATION_FREQUENCY_NORMAL = 1
        const val HYPHENATION_FREQUENCY_FULL = 2
    }
}

interface Spannable : Spanned {
    fun setSpan(what: Any?, start: Int, end: Int, flags: Int)
    fun removeSpan(what: Any?) {}
}

open class SpannableString(source: CharSequence) : Spannable {
    private val raw: String = source.toString()

    override fun setSpan(what: Any?, start: Int, end: Int, flags: Int) {}
    override val length: Int get() = raw.length
    override fun get(index: Int): Char = raw[index]
    override fun subSequence(startIndex: Int, endIndex: Int): CharSequence =
        SpannableString(raw.substring(startIndex, endIndex))

    override fun toString(): String = raw

    companion object {
        @JvmStatic
        fun valueOf(source: CharSequence): SpannableString =
            source as? SpannableString ?: SpannableString(source)
    }
}

open class TextPaint : Paint {
    @JvmField var bgColor: Int = 0
    @JvmField var baselineShift: Int = 0
    @JvmField var linkColor: Int = 0
    @JvmField var density: Float = 1f
    @JvmField var drawableState: IntArray? = null

    constructor() : super()
    constructor(flags: Int) : super(flags)
    constructor(p: Paint) : super(p)
}

open class StaticLayout(
    source: CharSequence,
    start: Int,
    end: Int,
    private val paint: TextPaint,
    private val width: Int,
    align: Alignment?,
    spacingMult: Float,
    spacingAdd: Float,
    includePad: Boolean,
) : Layout() {
    constructor(
        source: CharSequence,
        paint: TextPaint,
        width: Int,
        align: Alignment?,
        spacingMult: Float,
        spacingAdd: Float,
        includePad: Boolean,
    ) : this(source, 0, source.length, paint, width, align, spacingMult, spacingAdd, includePad)

    private val align: Alignment = align ?: Alignment.ALIGN_NORMAL
    private val lineHeight: Float = paint.getFontSpacing() * spacingMult + spacingAdd
    private val wrappedLines = ArrayList<String>()

    init {
        val slice = source.subSequence(start, end).toString()
        for (paragraph in slice.split('\n')) {
            wrapParagraph(paragraph)
        }
    }

    private fun wrapParagraph(paragraph: String) {
        if (paragraph.isEmpty()) {
            wrappedLines.add("")
            return
        }
        val iterator = BreakIterator.getLineInstance(Locale.ROOT).apply { setText(paragraph) }
        val currentLine = StringBuilder()
        var start = iterator.first()
        var end = iterator.next()
        while (end != BreakIterator.DONE) {
            val token = paragraph.substring(start, end)
            val candidate = currentLine.toString() + token.trimEnd()
            if (paint.measureText(candidate) <= width ||
                (currentLine.isEmpty() && paint.measureText(token.trimEnd()) <= width)
            ) {
                currentLine.append(token)
            } else {
                if (currentLine.isNotEmpty()) {
                    wrappedLines.add(currentLine.toString().trimEnd())
                    currentLine.setLength(0)
                }
                for (ch in token) {
                    if (currentLine.isNotEmpty() && paint.measureText(currentLine.toString() + ch) > width) {
                        wrappedLines.add(currentLine.toString())
                        currentLine.setLength(0)
                    }
                    currentLine.append(ch)
                }
            }
            start = end
            end = iterator.next()
        }
        wrappedLines.add(currentLine.toString().trimEnd())
    }

    override fun getLineCount(): Int = wrappedLines.size
    override fun getWidth(): Int = width
    override fun getHeight(): Int = (wrappedLines.size * lineHeight).toInt()
    fun getLineTop(line: Int): Int = (line * lineHeight).toInt()
    fun getLineBottom(line: Int): Int = ((line + 1) * lineHeight).toInt()
    fun getLineBaseline(line: Int): Int = (line * lineHeight - paint.getFontMetrics().ascent).toInt()
    fun getLineStart(line: Int): Int = 0
    fun getLineEnd(line: Int): Int = wrappedLines[line].length
    fun getLineWidth(line: Int): Float = paint.measureText(wrappedLines[line])
    fun getText(): CharSequence = wrappedLines.joinToString("\n")

    override fun draw(canvas: Canvas) {
        val ascent = -paint.getFontMetrics().ascent
        val savedAlign = paint.getTextAlign()
        paint.setTextAlign(Paint.Align.LEFT)
        for ((index, lineText) in wrappedLines.withIndex()) {
            val lineW = paint.measureText(lineText)
            val x = when (align) {
                Alignment.ALIGN_CENTER -> (width - lineW) / 2f
                Alignment.ALIGN_OPPOSITE -> width - lineW
                Alignment.ALIGN_NORMAL -> 0f
            }
            canvas.drawText(lineText, x, index * lineHeight + ascent, paint)
        }
        paint.setTextAlign(savedAlign)
    }

    class Builder private constructor(
        private val text: CharSequence,
        private val start: Int,
        private val end: Int,
        private val paint: TextPaint,
        private val width: Int,
    ) {
        private var align: Alignment = Alignment.ALIGN_NORMAL
        private var mult: Float = 1f
        private var add: Float = 0f
        private var includePad: Boolean = true

        fun setAlignment(a: Alignment): Builder = apply { align = a }
        fun setLineSpacing(spacingAdd: Float, spacingMult: Float): Builder = apply {
            add = spacingAdd
            mult = spacingMult
        }
        fun setIncludePad(pad: Boolean): Builder = apply { includePad = pad }
        fun setBreakStrategy(strategy: Int): Builder = this
        fun setHyphenationFrequency(frequency: Int): Builder = this
        fun setMaxLines(max: Int): Builder = this
        fun setEllipsize(where: Any?): Builder = this
        fun setTextDirection(dir: Any?): Builder = this

        fun build(): StaticLayout =
            StaticLayout(text, start, end, paint, width, align, mult, add, includePad)

        companion object {
            @JvmStatic
            fun obtain(
                text: CharSequence,
                start: Int,
                end: Int,
                paint: TextPaint,
                width: Int,
            ): Builder = Builder(text, start, end, paint, width)
        }
    }
}
