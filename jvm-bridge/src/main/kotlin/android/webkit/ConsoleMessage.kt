package android.webkit

class ConsoleMessage(
    private val msg: String? = null,
    private val src: String? = null,
    private val line: Int = 0,
    private val level: MessageLevel = MessageLevel.LOG,
) {
    constructor(text: String?, line: Int) : this(text, null, line, MessageLevel.LOG)

    enum class MessageLevel { TIP, LOG, WARNING, ERROR, DEBUG }

    fun message(): String? = msg
    fun sourceId(): String? = src
    fun lineNumber(): Int = line
    fun messageLevel(): MessageLevel = level
}
