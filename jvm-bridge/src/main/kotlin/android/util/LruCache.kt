package android.util

/**
 * Very small LRU cache shim. Extensions occasionally use it for in-memory memoization; eviction
 * callbacks are optional on desktop.
 */
open class LruCache<K, V>(maxSize: Int) {

	private val maxSize = maxSize.coerceAtLeast(1)
	private val map = object : LinkedHashMap<K, V>(maxSize, 0.75f, true) {
		override fun removeEldestEntry(eldest: MutableMap.MutableEntry<K, V>?): Boolean = size > this@LruCache.maxSize
	}

	@Synchronized
	open fun get(key: K): V? = map[key]

	@Synchronized
	open fun put(key: K, value: V): V? = map.put(key, value)

	@Synchronized
	open fun remove(key: K): V? = map.remove(key)

	@Synchronized
	open fun evictAll() = map.clear()

	@Synchronized
	open fun size(): Int = map.size

	@Synchronized
	open fun snapshot(): Map<K, V> = LinkedHashMap(map)

	protected open fun sizeOf(key: K, value: V): Int = 1

	protected open fun entryRemoved(evicted: Boolean, key: K, oldValue: V, newValue: V?) = Unit
}
