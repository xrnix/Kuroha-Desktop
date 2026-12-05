package android.webkit

import android.graphics.Bitmap

open class WebViewClient {
    open fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {}

    open fun onPageFinished(view: WebView, url: String) {}

    open fun onLoadResource(view: WebView, url: String) {}

    open fun onPageCommitVisible(view: WebView, url: String) {}

    open fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? =
        shouldInterceptRequest(view, request.getUrl().toString())

    open fun shouldInterceptRequest(view: WebView, url: String): WebResourceResponse? = null

    open fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean =
        shouldOverrideUrlLoading(view, request.getUrl().toString())

    open fun shouldOverrideUrlLoading(view: WebView, url: String): Boolean = false

    open fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {}

    open fun onReceivedError(view: WebView, errorCode: Int, description: String, failingUrl: String) {}

    open fun onReceivedHttpError(
        view: WebView,
        request: WebResourceRequest,
        errorResponse: WebResourceResponse,
    ) {}

    open fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean = false
}
