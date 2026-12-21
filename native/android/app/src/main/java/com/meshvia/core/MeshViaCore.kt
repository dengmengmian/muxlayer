package com.meshvia.core

/**
 * Kotlin facade over the Rust JNI library. All methods are blocking where the
 * Rust engine blocks; call them from a background executor, never the UI thread.
 */
object MeshViaCore {
    val loadError: String? = try {
        System.loadLibrary("meshvia_jni")
        null
    } catch (error: UnsatisfiedLinkError) {
        error.message ?: "libmeshvia_jni.so could not be loaded"
    }

    external fun nativeAbiVersion(): Int
    external fun nativeInfo(): String?
    external fun nativeCreate(configJson: String): Long
    external fun nativeTakeGlobalError(): String?
    external fun nativeStart(handle: Long): Int
    external fun nativeStop(handle: Long): Int
    external fun nativePushInbound(handle: Long, packet: ByteArray): Int
    external fun nativeDrainOutbound(handle: Long, buffer: ByteArray): Int
    external fun nativeNextEvent(handle: Long): String?
    external fun nativeSnapshot(handle: Long): String?
    external fun nativeLastError(handle: Long): String?
    external fun nativeRunSelfTest(handle: Long, family: Int, timeoutMs: Int): String?
    external fun nativePushNetworkChange(handle: Long, kind: Int, interfaceCount: Int): Int
    external fun nativeSetSocketProtector(handle: Long, protector: SocketProtector): Int
    external fun nativeDestroy(handle: Long)
}

/**
 * Implemented by the VpnService. Rust calls this before using an underlay
 * socket so the socket cannot be routed back into the tunnel.
 */
fun interface SocketProtector {
    fun protect(fd: Int): Boolean
}
