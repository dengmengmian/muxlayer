package com.meshvia.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.VpnService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.util.Log
import com.meshvia.core.MeshViaCore
import com.meshvia.core.SocketProtector
import org.json.JSONArray
import org.json.JSONObject
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.util.UUID
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit

/**
 * Android VpnService host for the portable Rust core.
 *
 * Split-tunnel routes only cover the virtual network, so application traffic is
 * not captured. The core still registers a VpnService.protect callback for any
 * underlay socket it creates (P1), preventing a tunnel loop in full-tunnel mode.
 */
class MeshViaVpnService : VpnService() {
    companion object {
        private const val TAG = "MeshViaVpn"
        const val ACTION_START = "com.meshvia.android.action.START"
        const val ACTION_STOP = "com.meshvia.android.action.STOP"
        const val ACTION_SELFTEST = "com.meshvia.android.action.SELFTEST"
        const val ACTION_STATUS = "com.meshvia.android.action.STATUS"
        const val EXTRA_CONFIG = "config"
        const val EXTRA_FAMILY = "family"
        const val EXTRA_SNAPSHOT = "snapshot"
        const val EXTRA_ERROR = "error"
        const val EXTRA_SELFTEST = "selftest"
        private const val KEY_CONFIG = "engine_config"
        private const val CHANNEL_ID = "meshvia_vpn"
        private const val NOTIFICATION_ID = 4301

        @Volatile var latestSnapshot: String? = null
            private set
        @Volatile var latestError: String? = null
            private set
        @Volatile var latestSelftest: String? = null
            private set
    }

    private val worker: ExecutorService = Executors.newSingleThreadExecutor()
    private val mainHandler = Handler(Looper.getMainLooper())
    private var scheduler: ScheduledExecutorService? = null
    @Volatile private var engineHandle = 0L
    @Volatile private var running = false
    @Volatile private var stopping = false
    private var tunFd: ParcelFileDescriptor? = null
    private var input: FileInputStream? = null
    private var output: FileOutputStream? = null
    private var readThread: Thread? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var screenReceiver: BroadcastReceiver? = null
    private var notificationActive = false
    private val writeBuffer = ByteArray(65535)

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        return when (intent?.action) {
            ACTION_STOP -> {
                stopTunnel("user")
                START_NOT_STICKY
            }
            ACTION_SELFTEST -> {
                if (engineHandle == 0L) {
                    stopSelf()
                    return START_NOT_STICKY
                }
                val family = intent.getIntExtra(EXTRA_FAMILY, 4)
                runSelftest(family)
                START_STICKY
            }
            ACTION_START, null -> {
                startForegroundNotification()
                val config = intent?.getStringExtra(EXTRA_CONFIG)
                    ?: getSharedPreferences("meshvia", Context.MODE_PRIVATE).getString(KEY_CONFIG, null)
                    ?: generateConfig()
                getSharedPreferences("meshvia", Context.MODE_PRIVATE)
                    .edit()
                    .putString(KEY_CONFIG, config)
                    .apply()
                startTunnel(config)
                START_STICKY
            }
            else -> START_NOT_STICKY
        }
    }

    override fun onRevoke() {
        stopTunnel("permission_revoked")
        super.onRevoke()
    }

    override fun onDestroy() {
        stopMonitors()
        val scheduled = scheduler
        scheduler = null
        closeStreams()
        val handle = engineHandle
        engineHandle = 0
        running = false
        if (handle != 0L) {
            worker.execute {
                scheduled?.shutdownNow()
                scheduled?.awaitTermination(2, TimeUnit.SECONDS)
                MeshViaCore.nativeStop(handle)
                MeshViaCore.nativeDestroy(handle)
            }
        } else {
            scheduled?.shutdownNow()
        }
        worker.shutdown()
        super.onDestroy()
    }

    private fun startTunnel(configJson: String) {
        if (engineHandle != 0L) {
            return
        }
        val loadError = MeshViaCore.loadError
        if (loadError != null) {
            failWith("native_library_unavailable", 8001, loadError)
            stopForeground(android.app.Service.STOP_FOREGROUND_REMOVE)
            notificationActive = false
            stopSelf()
            return
        }
        val builder = Builder()
            .setSession("MeshVia P0")
            .setMtu(1420)
            .addAddress("10.88.0.2", 24)
            .addAddress("fd88::2", 64)
            .addRoute("10.88.0.0", 24)
            .addRoute("fd88::", 64)
            .setBlocking(true)
        val fd = try {
            builder.establish()
        } catch (error: Exception) {
            null
        }
        if (fd == null) {
            failWith("permission_denied", 3001, "VpnService.Builder.establish() returned null")
            stopForeground(android.app.Service.STOP_FOREGROUND_REMOVE)
            notificationActive = false
            stopSelf()
            return
        }
        tunFd = fd
        val handle = MeshViaCore.nativeCreate(configJson)
        if (handle == 0L) {
            val error = MeshViaCore.nativeTakeGlobalError() ?: "{\"code\":2001}"
            latestError = error
            closeStreams()
            broadcastStatus()
            stopForeground(android.app.Service.STOP_FOREGROUND_REMOVE)
            notificationActive = false
            stopSelf()
            return
        }
        engineHandle = handle
        val protectorResult = MeshViaCore.nativeSetSocketProtector(
            handle,
            SocketProtector { candidate -> protect(candidate) }
        )
        if (protectorResult != 0) {
            Log.w(TAG, "socket protector registration failed: $protectorResult")
        }
        stopping = false
        worker.execute {
            val result = MeshViaCore.nativeStart(handle)
            if (result != 0) {
                latestError = MeshViaCore.nativeLastError(handle) ?: "{\"code\":1004}"
                running = false
                broadcastStatus()
                cleanupEngine(handle)
                mainHandler.post {
                    stopForeground(android.app.Service.STOP_FOREGROUND_REMOVE)
                    stopSelf()
                }
                return@execute
            }
            running = true
            latestError = null
            latestSelftest = null
            startPumps(handle, fd)
            startMonitors(handle)
            broadcastSnapshot(handle)
        }
    }

    private fun stopTunnel(reason: String) {
        if (stopping) {
            return
        }
        stopping = true
        running = false
        stopMonitors()
        val scheduled = scheduler
        scheduler = null
        closeStreams()
        val handle = engineHandle
        engineHandle = 0
        worker.execute {
            scheduled?.shutdownNow()
            scheduled?.awaitTermination(2, TimeUnit.SECONDS)
            if (handle != 0L) {
                MeshViaCore.nativeStop(handle)
                val snapshot = MeshViaCore.nativeSnapshot(handle)
                if (snapshot != null) latestSnapshot = snapshot
                MeshViaCore.nativeDestroy(handle)
            }
            Log.i(TAG, "tunnel stopped: $reason")
            broadcastStatus()
            mainHandler.post {
                if (notificationActive) {
                    stopForeground(android.app.Service.STOP_FOREGROUND_REMOVE)
                    notificationActive = false
                }
                stopSelf()
            }
        }
    }

    private fun cleanupEngine(handle: Long) {
        MeshViaCore.nativeStop(handle)
        MeshViaCore.nativeDestroy(handle)
        if (engineHandle == handle) {
            engineHandle = 0
        }
    }

    private fun startPumps(handle: Long, fd: ParcelFileDescriptor) {
        val inputStream = FileInputStream(fd.fileDescriptor)
        val outputStream = FileOutputStream(fd.fileDescriptor)
        input = inputStream
        output = outputStream
        readThread = Thread({
            val buffer = ByteArray(65535)
            while (running) {
                val length = try {
                    inputStream.read(buffer)
                } catch (_: IOException) {
                    break
                }
                if (length <= 0) break
                val packet = buffer.copyOf(length)
                val result = MeshViaCore.nativePushInbound(handle, packet)
                if (result == -4) {
                    Log.w(TAG, "inbound queue backpressure; packet dropped")
                }
            }
        }, "meshvia-tun-read").apply { start() }

        val scheduled = Executors.newScheduledThreadPool(2)
        scheduler = scheduled
        scheduled.scheduleAtFixedRate({
            if (!running) return@scheduleAtFixedRate
            var drained = 0
            while (drained < 64) {
                val length = MeshViaCore.nativeDrainOutbound(handle, writeBuffer)
                if (length <= 0) break
                try {
                    outputStream.write(writeBuffer, 0, length)
                } catch (_: IOException) {
                    break
                }
                drained++
            }
        }, 0, 10, TimeUnit.MILLISECONDS)
        scheduled.scheduleAtFixedRate({
            while (true) {
                val event = MeshViaCore.nativeNextEvent(handle) ?: break
                Log.i(TAG, "event $event")
            }
        }, 250, 250, TimeUnit.MILLISECONDS)
        scheduled.scheduleAtFixedRate({
            broadcastSnapshot(handle)
        }, 1000, 1000, TimeUnit.MILLISECONDS)
    }

    private fun startMonitors(handle: Long) {
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                MeshViaCore.nativePushNetworkChange(handle, 3, 1)
            }

            override fun onLost(network: Network) {
                MeshViaCore.nativePushNetworkChange(handle, 4, 0)
            }

            override fun onCapabilitiesChanged(
                network: Network,
                caps: NetworkCapabilities
            ) {
                MeshViaCore.nativePushNetworkChange(handle, 2, 1)
            }
        }
        networkCallback = callback
        try {
            getSystemService(ConnectivityManager::class.java)
                .registerDefaultNetworkCallback(callback)
        } catch (error: RuntimeException) {
            Log.w(TAG, "network callback registration failed", error)
        }

        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                when (intent?.action) {
                    Intent.ACTION_SCREEN_ON -> MeshViaCore.nativePushNetworkChange(handle, 5, 0)
                    Intent.ACTION_SCREEN_OFF -> MeshViaCore.nativePushNetworkChange(handle, 6, 0)
                }
            }
        }
        screenReceiver = receiver
        val filter = IntentFilter().apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_SCREEN_OFF)
        }
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            @Suppress("DEPRECATION")
            registerReceiver(receiver, filter)
        }
    }

    private fun stopMonitors() {
        networkCallback?.let { callback ->
            try {
                getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(callback)
            } catch (_: RuntimeException) {
                // Already unregistered or connectivity manager is gone.
            }
        }
        networkCallback = null
        screenReceiver?.let { receiver ->
            try {
                unregisterReceiver(receiver)
            } catch (_: IllegalArgumentException) {
                // Already unregistered.
            }
        }
        screenReceiver = null
    }

    private fun runSelftest(family: Int) {
        val handle = engineHandle
        if (handle == 0L || !running) {
            latestError = "{\"code\":1003,\"context\":\"tunnel is not running\"}"
            broadcastStatus()
            return
        }
        worker.execute {
            val report = MeshViaCore.nativeRunSelfTest(handle, family, 5000)
            if (report != null) {
                latestSelftest = report
            } else {
                latestError = MeshViaCore.nativeLastError(handle)
                    ?: "{\"code\":4009,\"context\":\"selftest returned no report\"}"
            }
            broadcastStatus()
        }
    }

    private fun broadcastSnapshot(handle: Long) {
        val snapshot = MeshViaCore.nativeSnapshot(handle)
        if (snapshot != null) {
            latestSnapshot = snapshot
        }
        broadcastStatus()
    }

    private fun broadcastStatus() {
        val intent = Intent(ACTION_STATUS)
            .setPackage(packageName)
            .putExtra(EXTRA_SNAPSHOT, latestSnapshot)
            .putExtra(EXTRA_ERROR, latestError)
            .putExtra(EXTRA_SELFTEST, latestSelftest)
        sendBroadcast(intent)
    }

    private fun failWith(code: String, errorCode: Int, detail: String) {
        latestError = JSONObject()
            .put("code", errorCode)
            .put("context", "$code: $detail")
            .toString()
        running = false
        broadcastStatus()
    }

    private fun closeStreams() {
        try {
            input?.close()
        } catch (_: IOException) {
        }
        try {
            output?.close()
        } catch (_: IOException) {
        }
        try {
            tunFd?.close()
        } catch (_: IOException) {
        }
        input = null
        output = null
        tunFd = null
        readThread?.let { reader ->
            reader.interrupt()
            try {
                reader.join(500)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
            }
        }
        readThread = null
    }

    private fun startForegroundNotification() {
        if (notificationActive) return
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val stopIntent = PendingIntent.getService(
            this,
            1,
            Intent(this, MeshViaVpnService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val notification: Notification = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_lock_lock)
            .setContentTitle(getString(R.string.vpn_notification_title))
            .setContentText(getString(R.string.vpn_notification_text))
            .setContentIntent(openIntent)
            .addAction(
                Notification.Action.Builder(
                    android.graphics.drawable.Icon.createWithResource(
                        this,
                        android.R.drawable.ic_lock_lock
                    ),
                    getString(R.string.vpn_notification_stop),
                    stopIntent
                ).build()
            )
            .setOngoing(true)
            .setCategory(Notification.CATEGORY_SERVICE)
            .build()
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
        notificationActive = true
    }

    private fun createNotificationChannel() {
        val manager = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.vpn_notification_channel),
            NotificationManager.IMPORTANCE_LOW
        )
        channel.description = "MeshVia virtual network status"
        manager.createNotificationChannel(channel)
    }

    private fun generateConfig(): String {
        val networkId = UUID.randomUUID().toString().replace("-", "")
        return JSONObject()
            .put("instance_id", "android-default")
            .put("network_id", networkId)
            .put("device_id", JSONObject.NULL)
            .put("display_name", "MeshVia Android P0")
            .put(
                "addresses",
                JSONArray()
                    .put(JSONObject().put("address", "10.88.0.2").put("prefix_len", 24))
                    .put(JSONObject().put("address", "fd88::2").put("prefix_len", 64))
            )
            .put("mtu", 1420)
            .put(
                "routes",
                JSONArray()
                    .put(JSONObject().put("destination", "10.88.0.0").put("prefix_len", 24))
                    .put(JSONObject().put("destination", "fd88::").put("prefix_len", 64))
            )
            .put("dns_servers", JSONArray())
            .put("split_tunnel", true)
            .put("packet_queue_capacity", 256)
            .toString()
    }
}
