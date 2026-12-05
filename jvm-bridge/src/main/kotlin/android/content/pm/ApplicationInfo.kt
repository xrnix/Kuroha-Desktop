package android.content.pm

open class ApplicationInfo {
    @JvmField var dataDir: String? = null
    @JvmField var packageName: String? = null
    @JvmField var sourceDir: String? = null
    @JvmField var nativeLibraryDir: String? = null
    @JvmField var flags: Int = 0
    @JvmField var targetSdkVersion: Int = 36
}
