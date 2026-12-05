@file:OptIn(ExperimentalStdlibApi::class)

package app.cash.quickjs

import com.dokar.quickjs.alias.def
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import java.io.Closeable
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ExecutionException
import java.util.concurrent.LinkedBlockingQueue
import kotlin.math.abs
import kotlin.math.truncate

/**
 * Thread-confined QuickJS bridge backed by an explicit message-passing actor loop.
 * Keeps all native QuickJS calls on one dedicated daemon thread.
 */
class QuickJs private constructor() : Closeable {
    private sealed interface Op {
        class Run<T>(
            val reply: CompletableFuture<T>,
            val action: suspend (com.dokar.quickjs.QuickJs) -> T,
        ) : Op

        data object Stop : Op
    }

    private val mailbox = LinkedBlockingQueue<Op>()
    private val actorThread = Thread(::eventLoop, "kuroha-qjs-actor").apply {
        isDaemon = true
        start()
    }

    private fun eventLoop() {
        val engine = com.dokar.quickjs.QuickJs.create(Dispatchers.Unconfined)
        try {
            while (true) {
                when (val op = mailbox.take()) {
                    is Op.Stop -> break
                    is Op.Run<*> -> executeOp(engine, op)
                }
            }
        } finally {
            engine.close()
        }
    }

    private fun <T> executeOp(engine: com.dokar.quickjs.QuickJs, op: Op.Run<T>) {
        try {
            val result = runBlocking(Dispatchers.Unconfined) { op.action(engine) }
            op.reply.complete(result)
        } catch (err: com.dokar.quickjs.QuickJsException) {
            op.reply.completeExceptionally(QuickJsException(err.message ?: "QuickJS error", err))
        } catch (err: Throwable) {
            op.reply.completeExceptionally(err)
        }
    }

    private fun <T> submit(action: suspend (com.dokar.quickjs.QuickJs) -> T): T {
        val future = CompletableFuture<T>()
        mailbox.put(Op.Run(future, action))
        return try {
            future.get()
        } catch (err: ExecutionException) {
            throw err.cause ?: err
        }
    }

    fun evaluate(script: String): Any? = evaluate(script, "<eval>")

    fun evaluate(script: String, fileName: String): Any? = submit { engine ->
        normalizeResult(engine.evaluate<Any?>(script, fileName, false))
    }

    fun compile(sourceCode: String, fileName: String): ByteArray = submit { engine ->
        engine.compile(sourceCode, fileName, false)
    }

    fun execute(bytecode: ByteArray): Any? = submit { engine ->
        normalizeResult(engine.evaluate<Any?>(bytecode))
    }

    @Suppress("DEPRECATION")
    fun <T : Any> set(name: String, type: Class<T>, obj: T) {
        submit { engine ->
            engine.def(name, type, obj)
        }
    }

    override fun close() {
        mailbox.offer(Op.Stop)
        actorThread.join(1000)
    }

    companion object {
        @JvmStatic
        fun create(): QuickJs = QuickJs()
    }
}

internal fun normalizeResult(value: Any?): Any? = when (value) {
    is List<*> -> Array(value.size) { i -> normalizeResult(value[i]) }
    is Long -> if (value in Int.MIN_VALUE..Int.MAX_VALUE) value.toInt() else value
    is Double -> if (value == truncate(value) && abs(value) <= Int.MAX_VALUE) value.toInt() else value
    else -> value
}
