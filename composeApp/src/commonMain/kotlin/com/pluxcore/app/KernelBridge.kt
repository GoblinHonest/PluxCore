package com.pluxcore.app

/**
 * Client-host view of the PluxCore kernel.
 *
 * On Android/iOS/desktop this is backed by the Rust kernel through
 * UniFFI (`rust/core` KernelHandle); on Web by the Wasm build.
 * Coarse-grained calls only: one call, one whole job.
 */
interface KernelBridge {
    /** Hot-install a .ppkg plugin package; returns the plugin id. */
    fun installPackage(packageBytes: ByteArray): String

    fun enable(id: String)
    fun disable(id: String)
    fun uninstall(id: String)

    /** Call an exported fn(i64) -> i64 on an active plugin. */
    fun callI64(id: String, export: String, arg: Long): Long

    /** Installed plugins as "id:State" lines, sorted by id. */
    fun listPlugins(): List<String>
}

/**
 * Placeholder until the UniFFI-generated bindings are dropped in.
 * Fails loudly instead of pretending plugins work.
 */
class UnboundKernelBridge : KernelBridge {
    private fun unbound(): Nothing =
        throw IllegalStateException(
            "Kernel bridge not bound yet: build rust/core and generate UniFFI bindings",
        )

    override fun installPackage(packageBytes: ByteArray): String = unbound()
    override fun enable(id: String): Unit = unbound()
    override fun disable(id: String): Unit = unbound()
    override fun uninstall(id: String): Unit = unbound()
    override fun callI64(id: String, export: String, arg: Long): Long = unbound()
    override fun listPlugins(): List<String> = unbound()
}
