package android.app

import android.content.Context
import android.content.DialogInterface
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.webkit.WebView
import android.widget.FrameLayout
import io.kuroha.bridge.WebViewBridge

open class Dialog @JvmOverloads constructor(
    private val context: Context,
    themeResId: Int = 0,
) : DialogInterface {
    private val window = Window()
    private val content = FrameLayout(context)
    private var showing = false
    private var cancelListener: DialogInterface.OnCancelListener? = null
    private var dismissListener: DialogInterface.OnDismissListener? = null

    open fun getContext(): Context = context

    open fun getWindow(): Window = window

    open fun setContentView(view: View) {
        content.removeAllViews()
        content.addView(view)
    }

    open fun setContentView(view: View, params: ViewGroup.LayoutParams) {
        content.removeAllViews()
        content.addView(view, params)
    }

    open fun setCancelable(flag: Boolean) {}

    open fun setCanceledOnTouchOutside(cancel: Boolean) {}

    open fun setOnCancelListener(listener: DialogInterface.OnCancelListener?) {
        cancelListener = listener
    }

    open fun setOnDismissListener(listener: DialogInterface.OnDismissListener?) {
        dismissListener = listener
    }

    open fun show() {
        if (showing) return
        showing = true
        if (this is Presentation) return
        findWebView(content)?.let { WebViewBridge.present(it, this) }
    }

    open fun isShowing(): Boolean = showing

    open fun hide() {
        showing = false
    }

    override fun cancel() {
        cancelListener?.onCancel(this)
        dismiss()
    }

    override fun dismiss() {
        if (!showing) return
        showing = false
        WebViewBridge.closedByUser(this)
        dismissListener?.onDismiss(this)
    }

    private companion object {
        fun findWebView(root: View): WebView? {
            if (root is WebView) return root
            if (root is ViewGroup) {
                for (i in 0 until root.getChildCount()) {
                    findWebView(root.getChildAt(i))?.let { return it }
                }
            }
            return null
        }
    }
}
