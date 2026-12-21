package com.meshvia.android

import android.content.Context
import android.content.Intent
import android.os.Build

/**
 * Stable integration surface for the Tauri Android app.
 *
 * Tauri must first obtain system VPN consent with VpnService.prepare() from an
 * Activity. After that, its Rust/Kotlin bridge can start/stop the service and
 * read the latest typed snapshot JSON. No shell, file or remote-desktop
 * operation crosses this boundary.
 */
object MeshViaBridge {
    @JvmStatic
    fun start(context: Context, configJson: String?) {
        val intent = Intent(context, MeshViaVpnService::class.java)
            .setAction(MeshViaVpnService.ACTION_START)
        if (configJson != null) {
            intent.putExtra(MeshViaVpnService.EXTRA_CONFIG, configJson)
        }
        if (Build.VERSION.SDK_INT >= 26) {
            context.startForegroundService(intent)
        } else {
            context.startService(intent)
        }
    }

    @JvmStatic
    fun stop(context: Context) {
        context.startService(
            Intent(context, MeshViaVpnService::class.java)
                .setAction(MeshViaVpnService.ACTION_STOP)
        )
    }

    @JvmStatic
    fun snapshotJson(): String? = MeshViaVpnService.latestSnapshot

    @JvmStatic
    fun errorJson(): String? = MeshViaVpnService.latestError

    /** Triggers an asynchronous selftest; read latestSelftest afterwards. */
    @JvmStatic
    fun selfTest(context: Context, family: Int) {
        context.startService(
            Intent(context, MeshViaVpnService::class.java)
                .setAction(MeshViaVpnService.ACTION_SELFTEST)
                .putExtra(MeshViaVpnService.EXTRA_FAMILY, family)
        )
    }
}
