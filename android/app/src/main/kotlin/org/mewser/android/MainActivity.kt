package org.mewser.android

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.browser.customtabs.CustomTabColorSchemeParams
import androidx.browser.customtabs.CustomTabsIntent
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat

class MainActivity : Activity() {

    private lateinit var statusDot: View
    private lateinit var statusText: TextView
    private lateinit var startButton: Button
    private lateinit var stopButton: Button
    private var pendingOpen = false
    private var isStarting = false

    private val stateReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            val running = intent?.getBooleanExtra(MewserService.EXTRA_RUNNING, false) ?: false
            val authUrl = intent?.getStringExtra(MewserService.EXTRA_AUTH_URL)
            val error = intent?.getStringExtra(MewserService.EXTRA_ERROR)
            isStarting = false
            renderState(running, false, error)
            if (running && pendingOpen && !authUrl.isNullOrBlank()) {
                pendingOpen = false
                launchBrowser(authUrl)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        configureSystemBars()
        requestNotificationPermissionIfNeeded()
        setContentView(buildContentView())
        renderState(MewserService.isRunning, false, MewserService.lastError)
        if (intent?.getBooleanExtra(EXTRA_OPEN_NOW, false) == true) onStartOrOpenClicked()
    }

    override fun onStart() {
        super.onStart()
        ContextCompat.registerReceiver(
            this,
            stateReceiver,
            IntentFilter(MewserService.ACTION_STATE_CHANGED),
            ContextCompat.RECEIVER_NOT_EXPORTED
        )
        if (MewserService.isRunning || !MewserService.lastError.isNullOrBlank()) isStarting = false
        renderState(MewserService.isRunning, isStarting, MewserService.lastError)
    }

    override fun onStop() {
        unregisterReceiver(stateReceiver)
        super.onStop()
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        if (intent?.getBooleanExtra(EXTRA_OPEN_NOW, false) == true) onStartOrOpenClicked()
    }

    private fun configureSystemBars() {
        window.statusBarColor = COLOR_BG
        window.navigationBarColor = COLOR_BG
        WindowCompat.getInsetsController(window, window.decorView).apply {
            isAppearanceLightStatusBars = false
            isAppearanceLightNavigationBars = false
        }
    }

    private fun buildContentView(): View {
        val icon = ImageView(this).apply {
            setImageResource(R.mipmap.ic_launcher)
            adjustViewBounds = true
            contentDescription = "Mewser"
            layoutParams = LinearLayout.LayoutParams(dp(72), dp(72)).apply {
                gravity = Gravity.CENTER_HORIZONTAL; bottomMargin = dp(14)
            }
        }
        val title = textView("Mewser", 26f, COLOR_TEXT, bold = true)
        val subtitle = textView("Text-first low-bandwidth browser", 14f, COLOR_MUTED).apply {
            setPadding(0, dp(4), 0, 0)
        }
        statusDot = View(this).apply {
            layoutParams = LinearLayout.LayoutParams(dp(8), dp(8)).apply { marginEnd = dp(8) }
        }
        statusText = textView("", 13f, COLOR_MUTED).apply {
            maxLines = 3
            ellipsize = TextUtils.TruncateAt.END
            gravity = Gravity.CENTER_VERTICAL
        }
        val statusPill = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = roundedBox(COLOR_BG, COLOR_BORDER, dp(1), dp(999).toFloat())
            setPadding(dp(14), dp(7), dp(14), dp(7))
            addView(statusDot)
            addView(statusText, LinearLayout.LayoutParams(WRAP, WRAP))
            layoutParams = LinearLayout.LayoutParams(WRAP, WRAP).apply {
                gravity = Gravity.CENTER_HORIZONTAL; topMargin = dp(20); bottomMargin = dp(24)
            }
        }
        startButton = actionButton(15f, true, dp(50)) { onStartOrOpenClicked() }
        stopButton = actionButton(14f, false, dp(46)) {
            pendingOpen = false
            isStarting = false
            stopService(Intent(this, MewserService::class.java))
            renderState(false, false, null)
        }.apply {
            text = "Stop Daemon"
            setTextColor(COLOR_DANGER_TEXT)
            background = rippleBox(COLOR_DANGER_BG, COLOR_DANGER_BORDER, dp(1), dp(999).toFloat(), COLOR_RIPPLE_LIGHT)
            (layoutParams as LinearLayout.LayoutParams).topMargin = dp(12)
        }
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            background = roundedBox(COLOR_SURFACE, COLOR_BORDER, dp(1), dp(20).toFloat())
            setPadding(dp(24), dp(30), dp(24), dp(26))
            listOf(icon, title, subtitle, statusPill, startButton, stopButton).forEach(::addView)
        }
        val cardWidth = (resources.displayMetrics.widthPixels - dp(48)).coerceIn(0, dp(400))
        val container = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setBackgroundColor(COLOR_BG)
            setPadding(dp(24), dp(32), dp(24), dp(32))
            addView(card, LinearLayout.LayoutParams(cardWidth, WRAP))
        }
        return ScrollView(this).apply {
            isFillViewport = true
            setBackgroundColor(COLOR_BG)
            addView(container, ViewGroup.LayoutParams(MATCH, WRAP))
        }
    }

    private fun renderState(running: Boolean, starting: Boolean, error: String?) {
        val (dotColor, textColor, label) = when {
            running -> Triple(COLOR_DOT_OK, COLOR_TEXT, "Running \u00b7 ${MewserService.DEFAULT_BIND_ADDR}")
            starting -> Triple(COLOR_DOT_WAIT, COLOR_TEXT, "Starting daemon...")
            !error.isNullOrBlank() -> Triple(COLOR_DOT_ERR, COLOR_DANGER_TEXT, "Error: $error")
            else -> Triple(COLOR_DOT_OFF, COLOR_MUTED, "Stopped")
        }
        statusDot.background = GradientDrawable().apply { shape = GradientDrawable.OVAL; setColor(dotColor) }
        statusText.setTextColor(textColor)
        statusText.text = label
        if (starting) {
            startButton.text = "Starting..."
            startButton.isEnabled = false
            startButton.setTextColor(COLOR_MUTED)
            startButton.background = roundedBox(COLOR_DISABLED_BG, COLOR_BORDER, dp(1), dp(999).toFloat())
        } else {
            startButton.text = if (running) "Open Mewser" else "Start & Open Mewser"
            startButton.isEnabled = true
            startButton.setTextColor(COLOR_BG)
            startButton.background = rippleBox(COLOR_ACCENT, null, 0, dp(999).toFloat(), COLOR_RIPPLE_DARK)
        }
        stopButton.visibility = if (running) View.VISIBLE else View.GONE
    }

    private fun onStartOrOpenClicked() {
        if (MewserService.isRunning) {
            val freshUrl = try { NativeBridge.mintAuthUrl() } catch (_: Throwable) { null } ?: MewserService.lastAuthUrl
            if (!freshUrl.isNullOrBlank()) {
                launchBrowser(freshUrl)
                return
            }
        }
        pendingOpen = true
        isStarting = true
        renderState(false, true, null)
        ContextCompat.startForegroundService(this, Intent(this, MewserService::class.java))
    }

    private fun launchBrowser(url: String) {
        val uri = Uri.parse(url)
        val colorParams = CustomTabColorSchemeParams.Builder()
            .setToolbarColor(COLOR_BG)
            .setNavigationBarColor(COLOR_BG)
            .build()
        val intent = CustomTabsIntent.Builder()
            .setDefaultColorSchemeParams(colorParams)
            .setColorScheme(CustomTabsIntent.COLOR_SCHEME_DARK)
            .setUrlBarHidingEnabled(true)
            .setShowTitle(true)
            .setShareState(CustomTabsIntent.SHARE_STATE_OFF)
            .build()
        try {
            intent.launchUrl(this, uri)
        } catch (_: ActivityNotFoundException) {
            startActivity(Intent(Intent.ACTION_VIEW, uri))
        }
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
            if (!granted) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 100)
        }
    }

    private fun textView(label: String, sizeSp: Float, color: Int, bold: Boolean = false) = TextView(this).apply {
        text = label
        setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp)
        if (bold) typeface = Typeface.create("sans-serif-medium", Typeface.BOLD)
        setTextColor(color)
        gravity = Gravity.CENTER
    }

    private fun actionButton(sizeSp: Float, bold: Boolean, heightPx: Int, onClick: () -> Unit) = Button(this).apply {
        isAllCaps = false; stateListAnimator = null; minHeight = 0; minimumHeight = 0
        setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp)
        typeface = Typeface.create("sans-serif-medium", if (bold) Typeface.BOLD else Typeface.NORMAL)
        setOnClickListener { onClick() }
        layoutParams = LinearLayout.LayoutParams(MATCH, heightPx)
    }

    private fun dp(value: Int): Int = (value * resources.displayMetrics.density).toInt()
    private fun roundedBox(fill: Int, stroke: Int?, strokeWidth: Int, radius: Float) = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE; cornerRadius = radius; setColor(fill)
        if (stroke != null && strokeWidth > 0) setStroke(strokeWidth, stroke)
    }
    private fun rippleBox(fill: Int, stroke: Int?, strokeWidth: Int, radius: Float, ripple: Int) = RippleDrawable(
        ColorStateList.valueOf(ripple), roundedBox(fill, stroke, strokeWidth, radius), roundedBox(Color.WHITE, null, 0, radius)
    )

    companion object {
        const val EXTRA_OPEN_NOW = "open_now"
        private const val MATCH = ViewGroup.LayoutParams.MATCH_PARENT
        private const val WRAP = ViewGroup.LayoutParams.WRAP_CONTENT
        private val COLOR_BG = Color.parseColor("#161819")
        private val COLOR_SURFACE = Color.parseColor("#1E2022")
        private val COLOR_BORDER = Color.parseColor("#2F3338")
        private val COLOR_TEXT = Color.parseColor("#E8EAED")
        private val COLOR_MUTED = Color.parseColor("#9AA0A6")
        private val COLOR_ACCENT = Color.parseColor("#8AB4F8")
        private val COLOR_DISABLED_BG = Color.parseColor("#2B2F33")
        private val COLOR_DANGER_BG = Color.parseColor("#3E1F1E")
        private val COLOR_DANGER_BORDER = Color.parseColor("#5C2B29")
        private val COLOR_DANGER_TEXT = Color.parseColor("#F28B82")
        private val COLOR_DOT_OK = Color.parseColor("#81C995")
        private val COLOR_DOT_WAIT = Color.parseColor("#FDD663")
        private val COLOR_DOT_OFF = Color.parseColor("#9AA0A6")
        private val COLOR_DOT_ERR = Color.parseColor("#F28B82")
        private val COLOR_RIPPLE_LIGHT = Color.parseColor("#33FFFFFF")
        private val COLOR_RIPPLE_DARK = Color.parseColor("#26161819")
    }
}
