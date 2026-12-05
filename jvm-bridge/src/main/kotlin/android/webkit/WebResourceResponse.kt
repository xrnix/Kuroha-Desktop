package android.webkit

import java.io.InputStream

open class WebResourceResponse(
    var mimeType: String?,
    var encoding: String?,
    var statusCode: Int,
    var reasonPhrase: String?,
    var responseHeaders: Map<String, String>?,
    var data: InputStream?,
) {
    constructor(mimeType: String?, encoding: String?, data: InputStream?) :
        this(mimeType, encoding, 200, null, null, data)

    fun setStatusCodeAndReasonPhrase(code: Int, phrase: String?) {
        statusCode = code
        reasonPhrase = phrase
    }
}
