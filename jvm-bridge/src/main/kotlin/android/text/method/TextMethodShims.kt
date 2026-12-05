package android.text.method

interface MovementMethod

open class LinkMovementMethod : MovementMethod {
    companion object {
        private val INSTANCE = LinkMovementMethod()

        @JvmStatic
        fun getInstance(): MovementMethod = INSTANCE
    }
}

interface TransformationMethod

open class PasswordTransformationMethod : TransformationMethod {
    companion object {
        private val INSTANCE = PasswordTransformationMethod()

        @JvmStatic
        fun getInstance(): PasswordTransformationMethod = INSTANCE
    }
}
