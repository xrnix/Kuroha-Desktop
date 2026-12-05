package io.kuroha.bridge

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Test

class QuoteVariantSpec {
    @Test
    fun swapsSmartAndAsciiApostrophes() {
        assertEquals("reader\u2019s", flipQuoteVariant("reader's"))
        assertEquals("reader's", flipQuoteVariant("reader\u2019s"))
        assertNull(flipQuoteVariant("chapter"))
    }
}
