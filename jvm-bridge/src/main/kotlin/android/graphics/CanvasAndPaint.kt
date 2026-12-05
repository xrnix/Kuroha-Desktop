package android.graphics

import java.awt.AlphaComposite
import java.awt.BasicStroke
import java.awt.Color
import java.awt.Font
import java.awt.Graphics2D
import java.awt.RenderingHints
import java.awt.Shape
import java.awt.font.FontRenderContext
import java.awt.font.TextAttribute
import java.awt.geom.AffineTransform
import java.awt.geom.Ellipse2D
import java.awt.geom.Line2D
import java.awt.geom.Rectangle2D
import java.awt.geom.RoundRectangle2D
import java.awt.image.BufferedImage
import java.io.File
import java.util.ArrayDeque
import kotlin.math.ceil
import kotlin.math.floor

class Typeface private constructor(
    internal val awtFont: Font,
    private val style: Int,
) {
    fun getStyle(): Int = style

    fun isBold(): Boolean = (style and BOLD) != 0

    fun isItalic(): Boolean = (style and ITALIC) != 0

    companion object {
        const val NORMAL = 0
        const val BOLD = 1
        const val ITALIC = 2
        const val BOLD_ITALIC = 3

        @JvmField val DEFAULT = Typeface(Font(Font.SANS_SERIF, Font.PLAIN, 1), NORMAL)
        @JvmField val DEFAULT_BOLD = Typeface(Font(Font.SANS_SERIF, Font.BOLD, 1), BOLD)
        @JvmField val SANS_SERIF = DEFAULT
        @JvmField val SERIF = Typeface(Font(Font.SERIF, Font.PLAIN, 1), NORMAL)
        @JvmField val MONOSPACE = Typeface(Font(Font.MONOSPACED, Font.PLAIN, 1), NORMAL)

        private fun toAwtStyle(style: Int): Int =
            (if ((style and BOLD) != 0) Font.BOLD else 0) or
                (if ((style and ITALIC) != 0) Font.ITALIC else 0)

        @JvmStatic
        fun create(family: Typeface?, style: Int): Typeface {
            val base = (family ?: DEFAULT).awtFont
            return Typeface(base.deriveFont(toAwtStyle(style)), style)
        }

        @JvmStatic
        fun create(familyName: String?, style: Int): Typeface {
            val resolved = when (familyName) {
                null, "sans-serif" -> Font.SANS_SERIF
                "serif" -> Font.SERIF
                "monospace" -> Font.MONOSPACED
                else -> familyName
            }
            return Typeface(Font(resolved, toAwtStyle(style), 1), style)
        }

        @JvmStatic
        fun defaultFromStyle(style: Int): Typeface = create(DEFAULT, style)

        @JvmStatic
        fun createFromFile(file: File): Typeface =
            try {
                Typeface(Font.createFont(Font.TRUETYPE_FONT, file), NORMAL)
            } catch (_: Exception) {
                DEFAULT
            }

        @JvmStatic
        fun createFromFile(path: String): Typeface = createFromFile(File(path))
    }
}

open class Paint() {
    enum class Style { FILL, STROKE, FILL_AND_STROKE }
    enum class Join { MITER, ROUND, BEVEL }
    enum class Cap { BUTT, ROUND, SQUARE }
    enum class Align { LEFT, CENTER, RIGHT }

    class FontMetrics {
        @JvmField var top: Float = 0f
        @JvmField var ascent: Float = 0f
        @JvmField var descent: Float = 0f
        @JvmField var bottom: Float = 0f
        @JvmField var leading: Float = 0f
    }

    private var color: Int = 0xFF000000.toInt()
    private var style: Style = Style.FILL
    private var strokeWidth: Float = 0f
    private var strokeMiter: Float = 4f
    private var textSize: Float = 12f
    private var textScaleX: Float = 1f
    private var letterSpacing: Float = 0f
    private var cap: Cap = Cap.BUTT
    private var join: Join = Join.MITER
    private var align: Align = Align.LEFT
    private var typeface: Typeface? = null
    private var antiAlias: Boolean = false
    private var filterBitmap: Boolean = false
    private var colorFilter: ColorFilter? = null

    constructor(flags: Int) : this() {
        setFlags(flags)
    }

    constructor(other: Paint) : this() {
        set(other)
    }

    fun set(other: Paint) {
        color = other.color
        style = other.style
        strokeWidth = other.strokeWidth
        strokeMiter = other.strokeMiter
        textSize = other.textSize
        textScaleX = other.textScaleX
        letterSpacing = other.letterSpacing
        cap = other.cap
        join = other.join
        align = other.align
        typeface = other.typeface
        antiAlias = other.antiAlias
        filterBitmap = other.filterBitmap
        colorFilter = other.colorFilter
    }

    fun reset() = set(Paint())

    fun setFlags(flags: Int) {
        antiAlias = (flags and ANTI_ALIAS_FLAG) != 0
        filterBitmap = (flags and FILTER_BITMAP_FLAG) != 0
    }

    fun getFlags(): Int =
        (if (antiAlias) ANTI_ALIAS_FLAG else 0) or
            (if (filterBitmap) FILTER_BITMAP_FLAG else 0)

    fun setAntiAlias(aa: Boolean) { antiAlias = aa }
    fun isAntiAlias(): Boolean = antiAlias
    fun setFilterBitmap(filter: Boolean) { filterBitmap = filter }
    fun isFilterBitmap(): Boolean = filterBitmap
    fun setDither(dither: Boolean) {}
    fun setColor(color: Int) { this.color = color }
    fun getColor(): Int = color
    fun setARGB(a: Int, r: Int, g: Int, b: Int) { color = (a shl 24) or (r shl 16) or (g shl 8) or b }
    fun setAlpha(a: Int) { color = (color and 0x00FFFFFF) or ((a and 0xFF) shl 24) }
    fun getAlpha(): Int = color ushr 24
    fun setStyle(style: Style) { this.style = style }
    fun getStyle(): Style = style
    fun setStrokeWidth(w: Float) { strokeWidth = w }
    fun getStrokeWidth(): Float = strokeWidth
    fun setStrokeMiter(miter: Float) { strokeMiter = miter.coerceAtLeast(1f) }
    fun setStrokeCap(cap: Cap) { this.cap = cap }
    fun setStrokeJoin(join: Join) { this.join = join }
    fun setTextSize(size: Float) { textSize = size }
    fun getTextSize(): Float = textSize
    fun setTextScaleX(scaleX: Float) { textScaleX = scaleX }
    fun getTextScaleX(): Float = textScaleX
    fun setLetterSpacing(spacing: Float) { letterSpacing = spacing }
    fun getLetterSpacing(): Float = letterSpacing
    fun setTextAlign(align: Align) { this.align = align }
    fun getTextAlign(): Align = align
    fun setTypeface(t: Typeface?): Typeface? { typeface = t; return t }
    fun getTypeface(): Typeface? = typeface
    fun setColorFilter(filter: ColorFilter?): ColorFilter? { colorFilter = filter; return filter }
    fun getColorFilter(): ColorFilter? = colorFilter
    fun setFakeBoldText(fake: Boolean) {}
    fun setUnderlineText(underline: Boolean) {}
    fun setShadowLayer(radius: Float, dx: Float, dy: Float, color: Int) {}

    internal fun buildFont(): Font {
        var font = (typeface ?: Typeface.DEFAULT).awtFont.deriveFont(textSize)
        if (textScaleX != 1f) {
            font = font.deriveFont(AffineTransform.getScaleInstance(textScaleX.toDouble(), 1.0))
        }
        if (letterSpacing != 0f) {
            font = font.deriveFont(mapOf(TextAttribute.TRACKING to letterSpacing))
        }
        return font
    }

    internal fun buildStroke(): BasicStroke {
        val c = when (cap) {
            Cap.ROUND -> BasicStroke.CAP_ROUND
            Cap.SQUARE -> BasicStroke.CAP_SQUARE
            Cap.BUTT -> BasicStroke.CAP_BUTT
        }
        val j = when (join) {
            Join.ROUND -> BasicStroke.JOIN_ROUND
            Join.BEVEL -> BasicStroke.JOIN_BEVEL
            Join.MITER -> BasicStroke.JOIN_MITER
        }
        return BasicStroke(strokeWidth.coerceAtLeast(1f), c, j, strokeMiter)
    }

    fun measureText(text: String): Float =
        if (text.isEmpty()) 0f else buildFont().getStringBounds(text, RENDER_CTX).width.toFloat()

    fun measureText(text: CharSequence, start: Int, end: Int): Float =
        measureText(text.subSequence(start, end).toString())

    fun measureText(text: CharArray, index: Int, count: Int): Float =
        measureText(String(text, index, count))

    fun getTextBounds(text: String, start: Int, end: Int, bounds: Rect) {
        val r = buildFont().createGlyphVector(RENDER_CTX, text.substring(start, end)).visualBounds
        bounds.set(
            floor(r.minX).toInt(),
            floor(r.minY).toInt(),
            ceil(r.maxX).toInt(),
            ceil(r.maxY).toInt(),
        )
    }

    fun getFontMetrics(): FontMetrics = FontMetrics().also { getFontMetrics(it) }

    fun getFontMetrics(metrics: FontMetrics): Float {
        val lm = buildFont().getLineMetrics("Ag", RENDER_CTX)
        metrics.ascent = -lm.ascent
        metrics.descent = lm.descent
        metrics.leading = lm.leading
        metrics.top = metrics.ascent * 1.1f
        metrics.bottom = metrics.descent * 1.1f
        return metrics.descent - metrics.ascent + metrics.leading
    }

    fun getFontSpacing(): Float = getFontMetrics(FontMetrics())
    fun ascent(): Float = getFontMetrics().ascent
    fun descent(): Float = getFontMetrics().descent
    fun hasGlyph(s: String): Boolean = buildFont().canDisplayUpTo(s) == -1

    companion object {
        const val ANTI_ALIAS_FLAG = 1
        const val FILTER_BITMAP_FLAG = 2
        const val DITHER_FLAG = 4
        private val RENDER_CTX = FontRenderContext(null, true, true)
    }
}

open class Canvas(private val bitmap: Bitmap) {
    private val gfx: Graphics2D = bitmap.image.createGraphics()
    private val stateStack = ArrayDeque<Pair<AffineTransform, Shape?>>()

    fun getWidth(): Int = bitmap.getWidth()

    fun getHeight(): Int = bitmap.getHeight()

    fun save(): Int {
        stateStack.push(gfx.transform to gfx.clip)
        return stateStack.size
    }

    fun restore() {
        if (stateStack.isEmpty()) return
        val (tx, clip) = stateStack.pop()
        gfx.transform = tx
        gfx.clip = clip
    }

    fun getSaveCount(): Int = stateStack.size + 1

    fun restoreToCount(saveCount: Int) {
        while (stateStack.size >= saveCount) restore()
    }

    fun translate(dx: Float, dy: Float) = gfx.translate(dx.toDouble(), dy.toDouble())

    fun scale(sx: Float, sy: Float) = gfx.scale(sx.toDouble(), sy.toDouble())

    fun scale(sx: Float, sy: Float, px: Float, py: Float) {
        gfx.translate(px.toDouble(), py.toDouble())
        gfx.scale(sx.toDouble(), sy.toDouble())
        gfx.translate(-px.toDouble(), -py.toDouble())
    }

    fun rotate(degrees: Float) = gfx.rotate(Math.toRadians(degrees.toDouble()))

    fun rotate(degrees: Float, px: Float, py: Float) =
        gfx.rotate(Math.toRadians(degrees.toDouble()), px.toDouble(), py.toDouble())

    fun concat(m: Matrix?) {
        if (m != null) gfx.transform(m.transform)
    }

    fun clipRect(l: Float, t: Float, r: Float, b: Float): Boolean {
        gfx.clip(Rectangle2D.Float(l, t, r - l, b - t))
        return true
    }

    fun clipRect(r: Rect): Boolean =
        clipRect(r.left.toFloat(), r.top.toFloat(), r.right.toFloat(), r.bottom.toFloat())

    fun clipRect(r: RectF): Boolean = clipRect(r.left, r.top, r.right, r.bottom)

    fun drawColor(color: Int) {
        val c = gfx.create() as Graphics2D
        c.transform = AffineTransform()
        c.composite = AlphaComposite.SrcOver
        c.color = Color(color, true)
        c.fillRect(0, 0, getWidth(), getHeight())
        c.dispose()
    }

    fun drawARGB(a: Int, r: Int, g: Int, b: Int) =
        drawColor((a shl 24) or (r shl 16) or (g shl 8) or b)

    fun drawRGB(r: Int, g: Int, b: Int) =
        drawColor(0xFF000000.toInt() or (r shl 16) or (g shl 8) or b)

    private fun configuredGraphics(p: Paint?): Graphics2D {
        val c = gfx.create() as Graphics2D
        val aa = p == null || p.isAntiAlias()
        c.setRenderingHint(
            RenderingHints.KEY_ANTIALIASING,
            if (aa) RenderingHints.VALUE_ANTIALIAS_ON else RenderingHints.VALUE_ANTIALIAS_OFF,
        )
        c.setRenderingHint(
            RenderingHints.KEY_TEXT_ANTIALIASING,
            if (aa) RenderingHints.VALUE_TEXT_ANTIALIAS_ON else RenderingHints.VALUE_TEXT_ANTIALIAS_OFF,
        )
        if (p != null && p.isFilterBitmap()) {
            c.setRenderingHint(RenderingHints.KEY_INTERPOLATION, RenderingHints.VALUE_INTERPOLATION_BILINEAR)
        }
        if (p != null) {
            c.color = Color(p.getColor(), true)
            c.stroke = p.buildStroke()
        }
        return c
    }

    private fun filterSource(b: Bitmap, p: Paint?): BufferedImage {
        val cf = p?.getColorFilter() as? ColorMatrixColorFilter ?: return b.image
        val w = b.getWidth()
        val h = b.getHeight()
        val px = b.image.getRGB(0, 0, w, h, null, 0, w)
        for (i in px.indices) {
            px[i] = cf.matrix.apply(px[i])
        }
        return BufferedImage(w, h, BufferedImage.TYPE_INT_ARGB).apply {
            setRGB(0, 0, w, h, px, 0, w)
        }
    }

    private fun bitmapGraphics(p: Paint?): Graphics2D {
        val c = configuredGraphics(p)
        if (p != null && p.getAlpha() < 255) {
            c.composite = AlphaComposite.getInstance(AlphaComposite.SRC_OVER, p.getAlpha() / 255f)
        }
        return c
    }

    fun drawBitmap(b: Bitmap, left: Float, top: Float, p: Paint?) {
        val c = bitmapGraphics(p)
        c.drawImage(filterSource(b, p), AffineTransform.getTranslateInstance(left.toDouble(), top.toDouble()), null)
        c.dispose()
    }

    fun drawBitmap(b: Bitmap, src: Rect?, dst: Rect, p: Paint?) {
        val s = src ?: Rect(0, 0, b.getWidth(), b.getHeight())
        val c = bitmapGraphics(p)
        c.drawImage(filterSource(b, p), dst.left, dst.top, dst.right, dst.bottom, s.left, s.top, s.right, s.bottom, null)
        c.dispose()
    }

    fun drawBitmap(b: Bitmap, src: Rect?, dst: RectF, p: Paint?) {
        val s = src ?: Rect(0, 0, b.getWidth(), b.getHeight())
        val c = bitmapGraphics(p)
        c.translate(dst.left.toDouble(), dst.top.toDouble())
        c.scale(
            dst.width().toDouble() / s.width().coerceAtLeast(1),
            dst.height().toDouble() / s.height().coerceAtLeast(1),
        )
        c.drawImage(filterSource(b, p), 0, 0, s.width(), s.height(), s.left, s.top, s.right, s.bottom, null)
        c.dispose()
    }

    fun drawBitmap(b: Bitmap, m: Matrix?, p: Paint?) {
        val c = bitmapGraphics(p)
        c.drawImage(filterSource(b, p), m?.transform ?: AffineTransform(), null)
        c.dispose()
    }

    private fun renderShape(s: Shape, p: Paint?) {
        val c = configuredGraphics(p)
        val st = p?.getStyle() ?: Paint.Style.FILL
        if (st != Paint.Style.STROKE) c.fill(s)
        if (st != Paint.Style.FILL) c.draw(s)
        c.dispose()
    }

    fun drawRect(l: Float, t: Float, r: Float, b: Float, p: Paint?) =
        renderShape(Rectangle2D.Float(l, t, r - l, b - t), p)

    fun drawRect(r: Rect, p: Paint?) =
        drawRect(r.left.toFloat(), r.top.toFloat(), r.right.toFloat(), r.bottom.toFloat(), p)

    fun drawRect(r: RectF, p: Paint?) = drawRect(r.left, r.top, r.right, r.bottom, p)

    fun drawRoundRect(r: RectF, rx: Float, ry: Float, p: Paint?) =
        renderShape(RoundRectangle2D.Float(r.left, r.top, r.width(), r.height(), rx * 2, ry * 2), p)

    fun drawRoundRect(l: Float, t: Float, r: Float, b: Float, rx: Float, ry: Float, p: Paint?) =
        drawRoundRect(RectF(l, t, r, b), rx, ry, p)

    fun drawCircle(cx: Float, cy: Float, radius: Float, p: Paint?) =
        renderShape(Ellipse2D.Float(cx - radius, cy - radius, radius * 2, radius * 2), p)

    fun drawOval(r: RectF, p: Paint?) =
        renderShape(Ellipse2D.Float(r.left, r.top, r.width(), r.height()), p)

    fun drawPath(path: Path, p: Paint?) = renderShape(path.shape, p)

    fun drawLine(x1: Float, y1: Float, x2: Float, y2: Float, p: Paint?) {
        val c = configuredGraphics(p)
        c.draw(Line2D.Float(x1, y1, x2, y2))
        c.dispose()
    }

    fun drawText(text: String, x: Float, y: Float, p: Paint) {
        if (text.isEmpty()) return
        val c = configuredGraphics(p)
        val font = p.buildFont()
        c.font = font
        val width = p.measureText(text)
        val dx = when (p.getTextAlign()) {
            Paint.Align.CENTER -> -width / 2f
            Paint.Align.RIGHT -> -width
            Paint.Align.LEFT -> 0f
        }
        val glyphs = font.createGlyphVector(c.fontRenderContext, text).getOutline(x + dx, y)
        val st = p.getStyle()
        if (st != Paint.Style.STROKE) c.fill(glyphs)
        if (st != Paint.Style.FILL) c.draw(glyphs)
        c.dispose()
    }

    fun drawText(text: CharSequence, start: Int, end: Int, x: Float, y: Float, p: Paint) =
        drawText(text.subSequence(start, end).toString(), x, y, p)
}
