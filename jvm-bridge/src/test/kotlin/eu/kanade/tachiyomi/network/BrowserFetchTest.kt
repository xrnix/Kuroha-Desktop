package eu.kanade.tachiyomi.network

import okhttp3.Request
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.IOException

class BrowserTransportSpec {
    private val sampleRequest = Request.Builder()
        .url("https://example.test/api")
        .header("User-Agent", "custom-ua")
        .header("X-Custom", "42")
        .build()

    @Test
    fun stripsUserAgentWhenBuildingFetchScript() {
        val script = BrowserTransport.script(7, sampleRequest, "https://example.test")
        assertTrue(script.contains("X-Custom"))
        assertFalse(script.contains("User-Agent"))
    }

    @Test
    fun decodesBase64BodyAndStripsContentEncoding() {
        val payload = """{"status":404,"headers":[["content-type","text/plain"],["content-encoding","br"]],"body":"aGVsbG8="}"""
        val response = BrowserTransport.toResponse(sampleRequest, payload)
        assertEquals(404, response.code)
        assertEquals("hello", response.body.string())
        assertNull(response.header("content-encoding"))
    }

    @Test
    fun mapsErrorPayloadToIOException() {
        assertThrows(IOException::class.java) {
            BrowserTransport.toResponse(sampleRequest, """{"error":"TypeError: Load failed"}""")
        }
    }
}
