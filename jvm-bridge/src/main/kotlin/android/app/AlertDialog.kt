package android.app

import android.content.Context
import android.content.DialogInterface
import android.view.View
import android.widget.Button

open class AlertDialog(context: Context) : Dialog(context) {
    private val positiveButton = Button(context)
    private val negativeButton = Button(context)
    private val neutralButton = Button(context)
    private var dialogTitle: CharSequence? = null
    private var dialogMessage: CharSequence? = null

    open fun getButton(whichButton: Int): Button =
        when (whichButton) {
            DialogInterface.BUTTON_POSITIVE -> positiveButton
            DialogInterface.BUTTON_NEGATIVE -> negativeButton
            else -> neutralButton
        }

    open fun setTitle(title: CharSequence?) {
        dialogTitle = title
    }

    open fun setMessage(message: CharSequence?) {
        dialogMessage = message
    }

    open fun setView(view: View) {
        setContentView(view)
    }

    internal fun bindButton(
        which: Int,
        text: CharSequence?,
        listener: DialogInterface.OnClickListener?,
    ) {
        val button = getButton(which)
        button.setText(text)
        button.setOnClickListener {
            listener?.onClick(this, which)
            dismiss()
        }
    }

    open class Builder @JvmOverloads constructor(
        context: Context,
        themeResId: Int = 0,
    ) {
        private val dialog = AlertDialog(context)
        private var dismissListener: DialogInterface.OnDismissListener? = null
        private var cancelListener: DialogInterface.OnCancelListener? = null

        fun getContext(): Context = dialog.getContext()

        open fun setTitle(title: CharSequence?): Builder = apply { dialog.setTitle(title) }

        open fun setTitle(titleId: Int): Builder = this

        open fun setMessage(message: CharSequence?): Builder = apply { dialog.setMessage(message) }

        open fun setMessage(messageId: Int): Builder = this

        open fun setView(view: View): Builder = apply { dialog.setView(view) }

        open fun setCancelable(cancelable: Boolean): Builder = this

        open fun setPositiveButton(
            text: CharSequence?,
            listener: DialogInterface.OnClickListener?,
        ): Builder = apply {
            dialog.bindButton(DialogInterface.BUTTON_POSITIVE, text, listener)
        }

        open fun setPositiveButton(
            textId: Int,
            listener: DialogInterface.OnClickListener?,
        ): Builder = setPositiveButton(if (textId == RES_OK) "OK" else "", listener)

        open fun setNegativeButton(
            text: CharSequence?,
            listener: DialogInterface.OnClickListener?,
        ): Builder = apply {
            dialog.bindButton(DialogInterface.BUTTON_NEGATIVE, text, listener)
        }

        open fun setNegativeButton(
            textId: Int,
            listener: DialogInterface.OnClickListener?,
        ): Builder = setNegativeButton(if (textId == RES_CANCEL) "Cancel" else "", listener)

        open fun setNeutralButton(
            text: CharSequence?,
            listener: DialogInterface.OnClickListener?,
        ): Builder = apply {
            dialog.bindButton(DialogInterface.BUTTON_NEUTRAL, text, listener)
        }

        open fun setOnDismissListener(listener: DialogInterface.OnDismissListener?): Builder = apply {
            dismissListener = listener
        }

        open fun setOnCancelListener(listener: DialogInterface.OnCancelListener?): Builder = apply {
            cancelListener = listener
        }

        open fun create(): AlertDialog {
            dismissListener?.let { dialog.setOnDismissListener(it) }
            cancelListener?.let { dialog.setOnCancelListener(it) }
            return dialog
        }

        open fun show(): AlertDialog = create().also { it.show() }
    }

    private companion object {
        const val RES_OK = 0x0104000a
        const val RES_CANCEL = 0x01040000
    }
}
