package dalvik.system

open class DexClassLoader(
    dexPath: String?,
    optimizedDirectory: String?,
    librarySearchPath: String?,
    parent: ClassLoader?,
) : ClassLoader(parent) {
    override fun findClass(name: String): Class<*> =
        throw ClassNotFoundException("$name (Android dex code can't run in Kuroha)")
}
