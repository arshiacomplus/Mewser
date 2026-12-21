package org.mewser.android

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import androidx.browser.customtabs.CustomTabsIntent
import androidx.core.content.ContextCompat

class MainActivity : Activity() {

    private lateinit var statusText: TextView
    private var pendingOpen = false

    private val stateReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            val running = intent?.getBooleanExtra(MewserService.EXTRA_RUNNING, false) ?: false
            val authUrl = intent?.getStringExtra(MewserService.EXTRA_AUTH_URL)
            val error = intent?.getStringExtra(MewserService.EXTRA_ERROR)
            updateStatus(running, error)
            if (running && pendingOpen && !authUrl.isNullOrBlank()) {
                pendingOpen = false
                launchBrowser(authUrl)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        requestNotificationPermissionIfNeeded()

        val density = resources.displayMetrics.density
        val pad = (24 * density).toInt()
        val gap = (12 * density).toInt()

        val title = TextView(this).apply {
            text = "Mewser"
            textSize = 28f
            setTextColor(Color.WHITE)
            gravity = Gravity.CENTER
        }

        statusText = TextView(this).apply {
            textSize = 15f
            setTextColor(Color.parseColor("#94a3b8"))
            gravity = Gravity.CENTER
            setPadding(0, gap, 0, gap * 2)
        }

        val startBtn = Button(this).apply {
            text = "Start / Open Mewser"
            setOnClickListener { onStartOrOpenClicked() }
        }

        val stopBtn = Button(this).apply {
            text = "Stop Daemon"
            setOnClickListener {
                pendingOpen = false
                stopService(Intent(this@MainActivity, MewserService::class.java))
                updateStatus(false, null)
            }
        }

        val stopParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply {
            topMargin = gap
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setBackgroundColor(Color.parseColor("#0f172a"))
            setPadding(pad, pad, pad, pad)
            addView(title)
            addView(statusText)
            addView(
                startBtn,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                )
            )
            addView(stopBtn, stopParams)
        }

        setContentView(root)
        updateStatus(MewserService.isRunning, MewserService.lastError)

        if (intent?.getBooleanExtra(EXTRA_OPEN_NOW, false) == true) {
            onStartOrOpenClicked()
        }
    }

    override fun onStart() {
        super.onStart()
        ContextCompat.registerReceiver(
            this,
            stateReceiver,
            IntentFilter(MewserService.ACTION_STATE_CHANGED),
            ContextCompat.RECEIVER_NOT_EXPORTED
        )
        updateStatus(MewserService.isRunning, MewserService.lastError)
    }

    override fun onStop() {
        unregisterReceiver(stateReceiver)
        super.onStop()
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        if (intent?.getBooleanExtra(EXTRA_OPEN_NOW, false) == true) {
            onStartOrOpenClicked()
        }
    }

    private fun onStartOrOpenClicked() {
        if (MewserService.isRunning) {
            val freshUrl = try {
                NativeBridge.mintAuthUrl()
            } catch (_: Throwable) {
                null
            } ?: MewserService.lastAuthUrl
            if (!freshUrl.isNullOrBlank()) {
                launchBrowser(freshUrl)
                return
            }
        }
        pendingOpen = true
        statusText.text = "Starting local daemon..."
        val serviceIntent = Intent(this, MewserService::class.java)
        ContextCompat.startForegroundService(this, serviceIntent)
    }

    private fun launchBrowser(url: String) {
        val uri = Uri.parse(url)
        try {
            CustomTabsIntent.Builder().build().launchUrl(this, uri)
        } catch (_: ActivityNotFoundException) {
            startActivity(Intent(Intent.ACTION_VIEW, uri))
        }
    }

    private fun updateStatus(running: Boolean, error: String?) {
        statusText.text = when {
            running -> "Running on ${MewserService.DEFAULT_BIND_ADDR}"
            !error.isNullOrBlank() -> "Error: $error"
            else -> "Stopped"
        }
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 100)
            }
        }
    }

    companion object {
        const val EXTRA_OPEN_NOW = "open_now"
    }
}
