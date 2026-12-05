package android.graphics

import java.awt.geom.AffineTransform
import java.awt.geom.Path2D

open class ColorFilter

class ColorMatrix @JvmOverloads constructor(src: FloatArray? = null) {
    internal val elements = floatArrayOf(
        1f, 0f, 0f, 0f, 0f,
        0f, 1f, 0f, 0f, 0f,
        0f, 0f, 1f, 0f, 0f,
        0f, 0f, 0f, 1f, 0f,
    )

    init {
        if (src != null) set(src)
    }

    fun set(src: FloatArray) {
        System.arraycopy(src, 0, elements, 0, 20)
    }

    fun getArray(): FloatArray = elements

    fun setSaturation(sat: Float) {
        val inv = 1f - sat
        val r = 0.213f * inv
        val g = 0.715f * inv
        val b = 0.072f * inv
        set(
            floatArrayOf(
                r + sat, g, b, 0f, 0f,
                r, g + sat, b, 0f, 0f,
                r, g, b + sat, 0f, 0f,
                0f, 0f, 0f, 1f, 0f,
            ),
        )
    }

    internal fun apply(argb: Int): Int {
        val a = (argb ushr 24).toFloat()
        val r = ((argb shr 16) and 0xFF).toFloat()
        val g = ((argb shr 8) and 0xFF).toFloat()
        val b = (argb and 0xFF).toFloat()
        val nr = clampChannel(elements[0] * r + elements[1] * g + elements[2] * b + elements[3] * a + elements[4])
        val ng = clampChannel(elements[5] * r + elements[6] * g + elements[7] * b + elements[8] * a + elements[9])
        val nb = clampChannel(elements[10] * r + elements[11] * g + elements[12] * b + elements[13] * a + elements[14])
        val na = clampChannel(elements[15] * r + elements[16] * g + elements[17] * b + elements[18] * a + elements[19])
        return (na shl 24) or (nr shl 16) or (ng shl 8) or nb
    }

    private fun clampChannel(v: Float): Int = v.toInt().coerceIn(0, 255)
}

class ColorMatrixColorFilter : ColorFilter {
    internal val matrix = ColorMatrix()

    constructor(matrix: ColorMatrix) {
        this.matrix.set(matrix.getArray())
    }

    constructor(array: FloatArray) {
        matrix.set(array)
    }
}

object Color {
    const val BLACK = 0xFF000000.toInt()
    const val WHITE = 0xFFFFFFFF.toInt()
    const val TRANSPARENT = 0
    const val GRAY = 0xFF888888.toInt()

    @JvmStatic
    fun argb(a: Int, r: Int, g: Int, b: Int): Int =
        (a shl 24) or (r shl 16) or (g shl 8) or b

    @JvmStatic
    fun rgb(r: Int, g: Int, b: Int): Int = argb(255, r, g, b)

    @JvmStatic
    fun parseColor(colorString: String): Int {
        val hex = if (colorString.startsWith("#")) colorString.substring(1) else colorString
        val raw = hex.toLong(16)
        return (if (hex.length == 6) raw or 0xFF000000L else raw).toInt()
    }
}

class Matrix {
    internal val transform = AffineTransform()

    fun reset() {
        transform.setToIdentity()
    }

    fun setScale(sx: Float, sy: Float) {
        transform.setToScale(sx.toDouble(), sy.toDouble())
    }

    fun setTranslate(dx: Float, dy: Float) {
        transform.setToTranslation(dx.toDouble(), dy.toDouble())
    }

    fun setRotate(degrees: Float) {
        transform.setToRotation(Math.toRadians(degrees.toDouble()))
    }

    fun postTranslate(dx: Float, dy: Float): Boolean {
        transform.preConcatenate(AffineTransform.getTranslateInstance(dx.toDouble(), dy.toDouble()))
        return true
    }

    fun postScale(sx: Float, sy: Float): Boolean {
        transform.preConcatenate(AffineTransform.getScaleInstance(sx.toDouble(), sy.toDouble()))
        return true
    }

    fun postScale(sx: Float, sy: Float, px: Float, py: Float): Boolean {
        val op = AffineTransform.getTranslateInstance(px.toDouble(), py.toDouble())
        op.scale(sx.toDouble(), sy.toDouble())
        op.translate(-px.toDouble(), -py.toDouble())
        transform.preConcatenate(op)
        return true
    }

    fun postRotate(degrees: Float): Boolean {
        transform.preConcatenate(AffineTransform.getRotateInstance(Math.toRadians(degrees.toDouble())))
        return true
    }

    fun postRotate(degrees: Float, px: Float, py: Float): Boolean {
        transform.preConcatenate(
            AffineTransform.getRotateInstance(Math.toRadians(degrees.toDouble()), px.toDouble(), py.toDouble()),
        )
        return true
    }

    fun preTranslate(dx: Float, dy: Float): Boolean {
        transform.translate(dx.toDouble(), dy.toDouble())
        return true
    }

    fun preScale(sx: Float, sy: Float): Boolean {
        transform.scale(sx.toDouble(), sy.toDouble())
        return true
    }
}

class Path {
    internal val shape = Path2D.Float()

    fun moveTo(x: Float, y: Float) = shape.moveTo(x, y)

    fun lineTo(x: Float, y: Float) = shape.lineTo(x, y)

    fun quadTo(x1: Float, y1: Float, x2: Float, y2: Float) = shape.quadTo(x1, y1, x2, y2)

    fun cubicTo(x1: Float, y1: Float, x2: Float, y2: Float, x3: Float, y3: Float) =
        shape.curveTo(x1, y1, x2, y2, x3, y3)

    fun close() = shape.closePath()

    fun reset() = shape.reset()
}

object PixelFormat {
    const val UNKNOWN = 0
    const val TRANSLUCENT = -3
    const val RGBA_8888 = 1
}

class Point @JvmOverloads constructor(
    @JvmField var x: Int = 0,
    @JvmField var y: Int = 0,
) {
    constructor(src: Point) : this(src.x, src.y)

    fun set(x: Int, y: Int) {
        this.x = x
        this.y = y
    }
}

class Rect @JvmOverloads constructor(
    @JvmField var left: Int = 0,
    @JvmField var top: Int = 0,
    @JvmField var right: Int = 0,
    @JvmField var bottom: Int = 0,
) {
    constructor(r: Rect) : this(r.left, r.top, r.right, r.bottom)

    fun width(): Int = right - left

    fun height(): Int = bottom - top

    fun centerX(): Int = (left + right) shr 1

    fun centerY(): Int = (top + bottom) shr 1

    fun exactCenterX(): Float = (left + right) * 0.5f

    fun exactCenterY(): Float = (top + bottom) * 0.5f

    fun isEmpty(): Boolean = left >= right || top >= bottom

    fun set(l: Int, t: Int, r: Int, b: Int) {
        left = l
        top = t
        right = r
        bottom = b
    }

    fun set(r: Rect) = set(r.left, r.top, r.right, r.bottom)

    fun offset(dx: Int, dy: Int) {
        left += dx
        right += dx
        top += dy
        bottom += dy
    }

    fun contains(x: Int, y: Int): Boolean = x in left until right && y in top until bottom

    override fun equals(other: Any?): Boolean =
        other is Rect && other.left == left && other.top == top && other.right == right && other.bottom == bottom

    override fun hashCode(): Int = ((left * 31 + top) * 31 + right) * 31 + bottom

    override fun toString(): String = "Rect($left, $top - $right, $bottom)"
}

open class RectF @JvmOverloads constructor(
    @JvmField var left: Float = 0f,
    @JvmField var top: Float = 0f,
    @JvmField var right: Float = 0f,
    @JvmField var bottom: Float = 0f,
) {
    constructor(r: Rect) : this(r.left.toFloat(), r.top.toFloat(), r.right.toFloat(), r.bottom.toFloat())
    constructor(r: RectF) : this(r.left, r.top, r.right, r.bottom)

    fun set(l: Float, t: Float, r: Float, b: Float) {
        left = l
        top = t
        right = r
        bottom = b
    }

    fun set(r: RectF) = set(r.left, r.top, r.right, r.bottom)

    fun width(): Float = right - left

    fun height(): Float = bottom - top

    fun centerX(): Float = (left + right) * 0.5f

    fun centerY(): Float = (top + bottom) * 0.5f

    fun isEmpty(): Boolean = left >= right || top >= bottom
}
