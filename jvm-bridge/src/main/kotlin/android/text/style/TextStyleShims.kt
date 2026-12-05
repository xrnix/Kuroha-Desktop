package android.text.style

import android.text.TextPaint

abstract class CharacterStyle {
    abstract fun updateDrawState(tp: TextPaint)
}

abstract class MetricAffectingSpan : CharacterStyle() {
    abstract fun updateMeasureState(textPaint: TextPaint)
}
