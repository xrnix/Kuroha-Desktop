package android.webkit

import android.os.Message

open class WebChromeClient {
    open fun onConsoleMessage(consoleMessage: ConsoleMessage): Boolean = false

    open fun onProgressChanged(view: WebView, newProgress: Int) {}

    open fun onReceivedTitle(view: WebView, title: String) {}

    open fun onCreateWindow(
        view: WebView,
        isDialog: Boolean,
        isUserGesture: Boolean,
        resultMsg: Message,
    ): Boolean = false

    open fun onCloseWindow(window: WebView) {}
}
