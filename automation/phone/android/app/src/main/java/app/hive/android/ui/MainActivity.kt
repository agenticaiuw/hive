package app.hive.android.ui

import android.app.Activity
import android.content.ClipboardManager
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
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import app.hive.android.BuildConfig
import app.hive.android.Control
import app.hive.android.Net
import app.hive.android.Node
import app.hive.android.Phone
import app.hive.android.Store
import app.hive.android.Update

/**
 * One app, as on iOS: 3-step setup (paste Hive pairing link, turn on phone control, allow background), then the
 * dashboard (over direct HTTPS/HTTP), with a top strip showing live phone-control status.
 */
class MainActivity : Activity() {
    private val ui = Handler(Looper.getMainLooper())
    private lateinit var setup: View
    private lateinit var dashboard: WebView
    private lateinit var strip: TextView
    private lateinit var stripAction: TextView
    private lateinit var server: EditText
    private lateinit var steps: TextView
    private lateinit var status: TextView
    private lateinit var update: Button
    private var latest: String? = null
    private var fileCallback: ValueCallback<Array<Uri>>? = null
    @Volatile private var activeBase: String = ""

    // Hive's dark-only obsidian + crisp blue design tokens.
    private val bg = Color.parseColor("#0E0F12")
    private val surface = Color.parseColor("#15171C")
    private val line = Color.parseColor("#353A47")
    private val fg = Color.parseColor("#F3F4F6")
    private val dim = Color.parseColor("#9CA3AF")
    private val honey = Color.parseColor("#5B9BF8")
    private val ink = Color.parseColor("#07101E")

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        Phone.init(this)
        @Suppress("DEPRECATION")
        window.statusBarColor = bg
        @Suppress("DEPRECATION")
        window.navigationBarColor = bg

        strip = TextView(this).apply {
            setTextColor(dim); textSize = 13f
        }
        stripAction = TextView(this).apply {
            text = "Setup"; setTextColor(honey); textSize = 13f; typeface = Typeface.DEFAULT_BOLD
            setPadding(dp(12), 0, 0, 0)
        }
        val stripRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(16), dp(8), dp(16), dp(8))
            setBackgroundColor(bg)
            addView(strip, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(stripAction, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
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
                    if (host == "127.0.0.1" || host == Uri.parse(activeBase).host) return false
                    startActivity(Intent(Intent.ACTION_VIEW, r.url)); return true
                }
            }
            webChromeClient = object : WebChromeClient() {
                override fun onShowFileChooser(v: WebView, cb: ValueCallback<Array<Uri>>, params: FileChooserParams): Boolean {
                    fileCallback?.onReceiveValue(null)
                    fileCallback = cb
                    val intent = Intent(Intent.ACTION_GET_CONTENT).apply {
                        addCategory(Intent.CATEGORY_OPENABLE)
                        type = "*/*"
                        putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                    }
                    return runCatching { startActivityForResult(Intent.createChooser(intent, "Attach photo or file"), 9042); true }
                        .getOrElse { fileCallback = null; false }
                }
            }
        }
        val dash = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(stripRow, MATCH_PARENT, WRAP_CONTENT)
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
        if (BuildConfig.SELF_UPDATE) {
            Thread { latest = Update.available() }.start()
        }
    }

    private fun form() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(24), dp(40), dp(24), dp(40))
        addView(text("Hive", 30f, fg, bold = true))
        addView(text("Your Hive's agents can use this phone the way you do, and you can ask Hive anything from here — over direct HTTPS with no VPN apps.", 15f, dim), gap(4))
        steps = text("", 15f, fg).also { addView(it, gap(24)) }

        addView(text("1  Connect", 17f, fg, bold = true), gap(24))
        addView(text("Open Settings on your Hive Server, copy its pairing link (https://…#code), and paste it here.", 14f, dim), gap(4))
        server = EditText(this@MainActivity).apply {
            hint = "https://…#code"
            setText(Store.server(this@MainActivity)); setTextColor(fg); setHintTextColor(dim); setSingleLine()
            inputType = InputType.TYPE_TEXT_VARIATION_URI
            setPadding(dp(14), dp(10), dp(14), dp(10))
            background = pill(surface, line, 12)
        }
        addView(server, gap(6))
        addView(button("Connect", primary = true) { connect() }, gap(8))

        addView(text("2  Phone control", 17f, fg, bold = true), gap(24))
        addView(text("In the list that opens, tap Hive (it may be under Downloaded apps) and turn it on. Turn it off there whenever you like.", 14f, dim), gap(4))
        addView(button("Turn on phone control") { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }, gap(8))

        addView(text("3  Keep it running", 17f, fg, bold = true), gap(24))
        addView(text("So Android doesn't pause Hive while the screen is off.", 14f, dim), gap(4))
        addView(button("Allow in the background") { battery() }, gap(8))

        update = button("Update Hive") { install() }.apply { visibility = View.GONE }
        addView(update, gap(24))
        status = text("", 13f, dim).also { addView(it, gap(24)) }
        addView(button("Open dashboard") { show(true) }, gap(16))
    }

    private fun connect() {
        val raw = server.text.toString().trim()
        if (raw.isEmpty()) {
            Node.status("Paste the https:// pairing link from Hive → Settings.")
            refresh()
            return
        }
        Node.status("Connecting…")
        refresh()
        Thread {
            val r = runCatching { Net.pair(raw, Phone.name()) }
            ui.post {
                r.onSuccess { (canonical, token) ->
                    Store.save(this, canonical, token)
                    server.setText(canonical)
                    Node.status("Connected to ${Net.shortLabel(canonical)}")
                    dashboard.loadUrl("about:blank")
                    refresh()
                }
                r.onFailure { e ->
                    Node.status(e.message ?: "Couldn't reach your Hive Server. Check the pairing link and try again.")
                    refresh()
                }
            }
        }.start()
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

    /** The dashboard, or setup. Connects directly to the configured HTTPS/HTTP server and signs in with the phone's token. */
    private fun show(dash: Boolean) {
        val conf = Store.load(this)
        if (dash && conf != null) {
            setup.visibility = View.GONE
            val base = conf.server.trimEnd('/')
            activeBase = base
            CookieManager.getInstance().apply {
                setCookie(base, "hive=${conf.token}; Path=/")
                flush()
            }
            if (dashboard.url.let { it == null || it == "about:blank" || !it.startsWith(base) }) {
                dashboard.loadUrl("$base/#key=${Uri.encode(conf.token)}")
            }
        } else {
            setup.visibility = View.VISIBLE
            prefillClipboardTicket()
        }
        refresh()
    }

    private fun prefillClipboardTicket() {
        if (server.text.toString().isNotBlank() && Store.load(this) != null) return
        val cm = getSystemService(CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        val clip = cm.primaryClip?.getItemAt(0)?.coerceToText(this)?.toString()?.trim() ?: return
        if (Net.parseLink(clip)?.second?.isNotEmpty() == true) server.setText(clip)
    }

    private fun refresh() {
        val paired = Store.load(this) != null
        val control = Control.on != null
        val tick = { ok: Boolean -> if (ok) "✓" else "○" }
        steps.text = "${tick(paired)}  Connected to your Hive\n${tick(control)}  Phone control on\n${tick(ignoringBattery())}  Runs in the background"
        status.text = Node.status
        strip.text = if (!control) "Phone control is off" else Node.status
        stripAction.text = if (!control) "Set up" else "Setup"
        update.visibility = if (BuildConfig.SELF_UPDATE && latest != null) View.VISIBLE else View.GONE
    }

    private val tick = object : Runnable { override fun run() { refresh(); ui.postDelayed(this, 1500) } }
    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != 9042) return
        val cb = fileCallback; fileCallback = null
        if (resultCode != RESULT_OK || data == null) { cb?.onReceiveValue(null); return }
        val uris = buildList {
            data.clipData?.let { clip -> for (i in 0 until clip.itemCount) clip.getItemAt(i)?.uri?.let(::add) }
            if (isEmpty()) data.data?.let(::add)
        }
        cb?.onReceiveValue(if (uris.isEmpty()) null else uris.toTypedArray())
    }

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
}
