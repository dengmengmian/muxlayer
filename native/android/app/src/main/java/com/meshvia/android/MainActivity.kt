package com.meshvia.android

import android.Manifest
import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import android.view.ViewGroup
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONObject

/**
 * Standalone P0 Android host UI. The production Tauri Android app will use
 * MeshViaBridge and the same VpnService; this Activity exists to exercise the
 * real system VPN permission and packet tunnel on a device.
 */
class MainActivity : Activity() {
    private lateinit var statusView: TextView
    private lateinit var metricsView: TextView
    private lateinit var errorView: TextView
    private lateinit var selftestView: TextView
    private var receiverRegistered = false

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (intent?.action != MeshViaVpnService.ACTION_STATUS) return
            render(
                intent.getStringExtra(MeshViaVpnService.EXTRA_SNAPSHOT),
                intent.getStringExtra(MeshViaVpnService.EXTRA_ERROR),
                intent.getStringExtra(MeshViaVpnService.EXTRA_SELFTEST)
            )
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        buildUi()
        requestNotificationPermission()
    }

    override fun onStart() {
        super.onStart()
        val filter = IntentFilter(MeshViaVpnService.ACTION_STATUS)
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            @Suppress("DEPRECATION")
            registerReceiver(receiver, filter)
        }
        receiverRegistered = true
        render(
            MeshViaVpnService.latestSnapshot,
            MeshViaVpnService.latestError,
            MeshViaVpnService.latestSelftest
        )
    }

    override fun onStop() {
        if (receiverRegistered) {
            unregisterReceiver(receiver)
            receiverRegistered = false
        }
        super.onStop()
    }

    private fun buildUi() {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(22), dp(28), dp(22), dp(28))
        }
        root.addView(title("MeshVia Android · P0", 26f))
        root.addView(body("本地 TUN 与 Rust Core 适配验证。未加入 Mesh，不提供远程控制或公网发布。"))
        statusView = title("隧道状态：读取中", 18f)
        root.addView(statusView)
        metricsView = body("尚无运行时快照。")
        root.addView(metricsView)
        errorView = body("")
        errorView.setTextColor(0xFFB3453C.toInt())
        root.addView(errorView)
        selftestView = body("尚未执行系统回环自测。")
        root.addView(selftestView)

        root.addView(button("启动本地测试隧道") {
            requestVpnPermission()
        })
        root.addView(button("停止隧道") { sendStop() })
        root.addView(button("IPv4 回环自测") { sendSelftest(4) })
        root.addView(button("IPv6 回环自测") { sendSelftest(6) })
        root.addView(
            body(
                "自测会把合法 ICMP Echo 写入虚拟网卡，只有系统网络栈真实回包才通过。" +
                    "模拟器或 JVM 测试不能替代真机验收。"
            )
        )
        setContentView(root)
    }

    private fun requestVpnPermission() {
        val prepare = VpnService.prepare(this)
        if (prepare != null) {
            startActivityForResult(prepare, REQUEST_VPN)
        } else {
            sendStart()
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != REQUEST_VPN) return
        if (resultCode == RESULT_OK) {
            sendStart()
        } else {
            errorView.text = "系统 VPN 授权被拒绝（未启动隧道）"
        }
    }

    private fun sendStart() {
        val intent = Intent(this, MeshViaVpnService::class.java)
            .setAction(MeshViaVpnService.ACTION_START)
        if (Build.VERSION.SDK_INT >= 26) {
            startForegroundService(intent)
        } else {
            startService(intent)
        }
    }

    private fun sendStop() {
        startService(
            Intent(this, MeshViaVpnService::class.java)
                .setAction(MeshViaVpnService.ACTION_STOP)
        )
    }

    private fun sendSelftest(family: Int) {
        startService(
            Intent(this, MeshViaVpnService::class.java)
                .setAction(MeshViaVpnService.ACTION_SELFTEST)
                .putExtra(MeshViaVpnService.EXTRA_FAMILY, family)
        )
    }

    private fun render(snapshotJson: String?, errorJson: String?, selftestJson: String?) {
        if (snapshotJson != null) {
            val snapshot = JSONObject(snapshotJson)
            val state = snapshot.optString("state", "unknown")
            statusView.text = "隧道状态：${stateLabel(state)}（$state）"
            val metrics = snapshot.optJSONObject("metrics")
            metricsView.text = if (metrics == null) {
                "尚无运行时指标。"
            } else {
                "接收 ${metrics.optLong("packets_in")} 包 / ${metrics.optLong("bytes_in")} B\n" +
                    "发送 ${metrics.optLong("packets_out")} 包 / ${metrics.optLong("bytes_out")} B\n" +
                    "丢弃 ${metrics.optLong("packet_drops")} · 自测通过 ${metrics.optLong("selftests_passed")}" +
                    " · 失败 ${metrics.optLong("selftests_failed")}"
            }
        } else {
            statusView.text = "隧道状态：未启动"
            metricsView.text = "尚无运行时快照。"
        }
        errorView.text = errorJson?.let {
            val error = JSONObject(it)
            "错误 ${error.optInt("code")}：${error.optString("context")}"
        } ?: ""
        selftestView.text = selftestJson?.let {
            val report = JSONObject(it)
            if (report.optBoolean("passed")) {
                "最近自测：通过，RTT ${report.optLong("rtt_micros") / 1000} ms"
            } else {
                val error = report.optJSONObject("error")
                "最近自测：未通过" + (error?.let { item -> "（${item.optInt("code")}）" } ?: "")
            }
        } ?: "尚未执行系统回环自测。"
    }

    private fun stateLabel(state: String): String = when (state) {
        "running" -> "运行中"
        "starting" -> "启动中"
        "stopping" -> "停止中"
        "stopped" -> "已停止"
        "failed" -> "失败"
        "created" -> "未启动"
        else -> "未知"
    }

    private fun requestNotificationPermission() {
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQUEST_NOTIFICATIONS)
        }
    }

    private fun title(text: String, size: Float): TextView = TextView(this).apply {
        this.text = text
        textSize = size
        setPadding(0, dp(8), 0, dp(8))
    }

    private fun body(text: String): TextView = TextView(this).apply {
        this.text = text
        textSize = 14f
        setPadding(0, dp(4), 0, dp(10))
    }

    private fun button(label: String, action: () -> Unit): Button = Button(this).apply {
        text = label
        setOnClickListener { action() }
        layoutParams = LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.WRAP_CONTENT
        ).apply { topMargin = dp(6) }
    }

    private fun dp(value: Int): Int =
        (value * resources.displayMetrics.density).toInt()

    companion object {
        private const val REQUEST_VPN = 1001
        private const val REQUEST_NOTIFICATIONS = 1002
    }
}
