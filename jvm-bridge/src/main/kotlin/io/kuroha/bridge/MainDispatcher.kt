@file:OptIn(InternalCoroutinesApi::class)

package io.kuroha.bridge

import android.os.Handler
import android.os.Looper
import kotlinx.coroutines.InternalCoroutinesApi
import kotlinx.coroutines.MainCoroutineDispatcher
import kotlinx.coroutines.internal.MainDispatcherFactory
import kotlin.coroutines.CoroutineContext

object KurohaMainDispatcher : MainCoroutineDispatcher() {
    private val mainHandler by lazy { Handler(Looper.getMainLooper()) }

    override val immediate: MainCoroutineDispatcher = object : MainCoroutineDispatcher() {
        override val immediate: MainCoroutineDispatcher
            get() = this

        override fun isDispatchNeeded(context: CoroutineContext): Boolean =
            !Looper.getMainLooper().isCurrentThread

        override fun dispatch(context: CoroutineContext, block: Runnable) {
            KurohaMainDispatcher.dispatch(context, block)
        }
    }

    override fun dispatch(context: CoroutineContext, block: Runnable) {
        mainHandler.post(block)
    }
}

class KurohaMainDispatcherFactory : MainDispatcherFactory {
    override val loadPriority: Int = 0

    override fun createDispatcher(
        allFactories: List<MainDispatcherFactory>,
    ): MainCoroutineDispatcher = KurohaMainDispatcher
}
