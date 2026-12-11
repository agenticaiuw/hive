package app.hive.android.ui

import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import app.hive.android.Control
import app.hive.android.Net
import app.hive.android.Node
import app.hive.android.Phone
import app.hive.android.Store
import app.hive.android.Update

/**
 * One app, as the owner asked of the iPhone's: setup until the phone is one of Hive's devices, then the dashboard (the
 * same page the Hive Server shows at `/`), with a line on top that says whether agents can use the phone.
 */
class MainActivity : Activity() {
    private val ui = Handler(Looper.getMainLooper())
    private lateinit var setup: View
    private lateinit var dashboard: WebView
    private lateinit var strip: TextView
    private lateinit var server: EditText
    private lateinit var steps: TextView
    private lateinit var status: TextView
    private lateinit var update: Button
    private var latest: String? = null

    // Hive's dark-only Ink/Honey design tokens.
    private val bg = Color.parseColor("#14110F")
    private val surface = Color.parseColor("#1C1916")
    private val line = Color.parseColor("#48413A")
    private val fg = Color.parseColor("#F6F1E6")
    private val dim = Color.parseColor("#B5ADA2")
    private val honey = Color.parseColor("#F0B43A")
    private val ink = Color.parseColor("#1D1404")

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        Phone.init(this)
        @Suppress("DEPRECATION")
        window.statusBarColor = bg
        @Suppress("DEPRECATION")
        window.navigationBarColor = bg

        strip = TextView(this).apply {
            setPadding(dp(16), dp(8), dp(16), dp(8)); setTextColor(dim); textSize = 13f; setBackgroundColor(bg)
            setOnClickListener { show(false) }
        }
        dashboard = WebView(this).apply {
            setBackgroundColor(bg)
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            webViewClient = object : WebViewClient() {
                // The dashboard stays here; a link to anywhere else opens in the phone's browser.
                override fun shouldOverrideUrlLoading(v: WebView, r: WebResourceRequest): Boolean {
                    val host = r.url.host ?: return false
                    if (host == Uri.parse(Store.server(this@MainActivity)).host) return false
                    startActivity(Intent(Intent.ACTION_VIEW, r.url)); return true
                }
            }
        }
        val dash = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(strip, MATCH_PARENT, WRAP_CONTENT)
            addView(dashboard, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
        setup = ScrollView(this).apply { setBackgroundColor(bg); addView(form()) }
        // Android 15 (targetSdk 35) enforces edge-to-edge; inset root so system bars and IME never overlap UI.
        val root = FrameLayout(this).apply {
            setBackgroundColor(bg)
            setOnApplyWindowInsetsListener { v, insets ->
                val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
                v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                insets
            }
            addView(dash)
            addView(setup)
        }
        setContentView(root)

        val ready = Store.load(this) != null && Control.on != null
        show(ready)
        Thread { latest = Update.available() }.start()
    }

    private fun form() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(24), dp(40), dp(24), dp(40))
        addView(text("Hive", 30f, fg, bold = true))
        addView(text("Your Hive's agents can use this phone the way you do, and you can ask Hive anything from here.", 15f, dim), gap(4))
        steps = text("", 15f, fg).also { addView(it, gap(24)) }

        addView(text("1  Tailscale", 17f, fg, bold = true), gap(24))
        addView(text("Install the Tailscale app, turn it on, and sign in with the same account as your Hive Server. It's how this phone reaches your Hive, privately.", 14f, dim), gap(4))
        addView(button("Open Tailscale") { tailscale() }, gap(8))

        addView(text("2  Connect", 17f, fg, bold = true), gap(24))
        addView(text("Your Hive Server's address. Leave it as it is unless your dashboard shows another one.", 14f, dim), gap(4))
        server = EditText(this@MainActivity).apply {
            setText(Store.server(this@MainActivity)); setTextColor(fg); setHintTextColor(dim); setSingleLine()
            inputType = InputType.TYPE_TEXT_VARIATION_URI
            setPadding(dp(14), dp(10), dp(14), dp(10))
            background = pill(surface, line, 12)
        }
        addView(server, gap(6))
        addView(button("Connect", primary = true) { connect() }, gap(8))

        addView(text("3  Phone control", 17f, fg, bold = true), gap(24))
        addView(text("In the list that opens, tap Hive (it may be under Downloaded apps) and turn it on. Turn it off there whenever you like.", 14f, dim), gap(4))
        addView(button("Turn on phone control") { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }, gap(8))

        addView(text("4  Keep it running", 17f, fg, bold = true), gap(24))
        addView(text("So Android doesn't pause Hive while the screen is off.", 14f, dim), gap(4))
        addView(button("Allow in the background") { battery() }, gap(8))

        update = button("Update Hive") { install() }.apply { visibility = View.GONE }
        addView(update, gap(24))
        status = text("", 13f, dim).also { addView(it, gap(24)) }
        addView(button("Open dashboard") { show(true) }, gap(16))
    }

    private fun connect() {
        val raw = server.text.toString().trim().trimEnd('/')
        val url = if (raw.startsWith("http")) raw else "http://$raw"
        Node.status("Connecting to $url…")
        Thread {
            val r = runCatching { Net.pair(url, Phone.name()) }
            ui.post {
                r.onSuccess { token -> Store.save(this, url, token); Node.status("Connected to $url"); refresh(); dashboard.loadUrl("about:blank") }
                r.onFailure { e -> Node.status(if (e is java.io.IOException) "Can't reach $url. Is Tailscale on and signed in to the same account as your Hive Server?" else e.message ?: "$e") }
                refresh()
            }
        }.start()
    }

    private fun tailscale() {
        val open = packageManager.getLaunchIntentForPackage(TAILSCALE)
        startActivity(open ?: Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=$TAILSCALE")))
    }

    private fun battery() {
        if (ignoringBattery()) { Node.status("Hive already runs in the background."); return }
        startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName")))
    }

    private fun ignoringBattery() = (getSystemService(POWER_SERVICE) as PowerManager).isIgnoringBatteryOptimizations(packageName)

    private fun install() {
        if (!packageManager.canRequestPackageInstalls()) {
            Node.status("Allow Hive to install its updates, then tap Update again.")
            startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName")))
            return
        }
        Node.status("Downloading the update…")
        Thread { runCatching { Update.install(this) }.onFailure { Node.status("The update didn't download: ${it.message}") } }.start()
    }

    /** The dashboard, or setup. The dashboard is signed in with this phone's own key, which the server takes as a cookie. */
    private fun show(dash: Boolean) {
        val conf = Store.load(this)
        if (dash && conf != null) {
            CookieManager.getInstance().apply {
                setCookie(conf.server, "hive=${conf.token}; Path=/")
                flush()
            }
            if (dashboard.url.let { it == null || it == "about:blank" || !it.startsWith(conf.server) }) dashboard.loadUrl(conf.server + "/")
            setup.visibility = View.GONE
        } else setup.visibility = View.VISIBLE
        refresh()
    }

    private fun refresh() {
        val paired = Store.load(this) != null
        val control = Control.on != null
        val tick = { ok: Boolean -> if (ok) "✓" else "○" }
        steps.text = "${tick(packageManager.getLaunchIntentForPackage(TAILSCALE) != null)}  Tailscale installed\n" +
            "${tick(paired)}  Connected to your Hive\n${tick(control)}  Phone control on\n${tick(ignoringBattery())}  Runs in the background"
        status.text = Node.status
        strip.text = when {
            !control -> "Phone control is off · tap to set up"
            else -> Node.status + " · tap for setup"
        }
        update.visibility = if (latest != null) View.VISIBLE else View.GONE
    }

    private val tick = object : Runnable { override fun run() { refresh(); ui.postDelayed(this, 1500) } }
    override fun onResume() { super.onResume(); ui.post(tick) }
    override fun onPause() { super.onPause(); ui.removeCallbacks(tick) }

    @Deprecated("Back moves within the dashboard, then to setup, then out.")
    override fun onBackPressed() {
        when {
            setup.visibility == View.GONE && dashboard.canGoBack() -> dashboard.goBack()
            setup.visibility == View.VISIBLE && Store.load(this) != null -> show(true)
            else -> @Suppress("DEPRECATION") super.onBackPressed()
        }
    }

    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()
    private fun gap(top: Int) = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(top) }
    private fun text(t: String, size: Float, color: Int, bold: Boolean = false) = TextView(this).apply {
        text = t; textSize = size; setTextColor(color); if (bold) typeface = Typeface.DEFAULT_BOLD
    }
    private fun pill(fill: Int, stroke: Int, radiusDp: Int) = GradientDrawable().apply {
        setColor(fill); setStroke(dp(1), stroke); cornerRadius = dp(radiusDp).toFloat()
    }
    private fun button(t: String, primary: Boolean = false, go: () -> Unit) = Button(this).apply {
        text = t; isAllCaps = false; gravity = Gravity.CENTER; textSize = 14f
        setTextColor(if (primary) ink else fg)
        if (primary) typeface = Typeface.DEFAULT_BOLD
        setPadding(dp(16), dp(10), dp(16), dp(10))
        background = pill(if (primary) honey else surface, if (primary) honey else line, 999)
        setOnClickListener { go() }
    }

    companion object { const val TAILSCALE = "com.tailscale.ipn" }
}
