package app.cash.quickjs

class QuickJsException @JvmOverloads constructor(
    message: String?,
    cause: Throwable? = null,
) : RuntimeException(message, cause)
