package app.hive.android

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Path
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.util.Base64
import android.view.Display
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction
import java.io.ByteArrayOutputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/** This phone's name as the owner set it (Settings → About phone), shown on the dashboard's Nodes. */
object Phone {
    @Volatile private var name: String = Build.MODEL
    fun init(c: Context) { name = Settings.Global.getString(c.contentResolver, "device_name")?.takeIf { it.isNotBlank() } ?: Build.MODEL }
    fun name() = name
}

/**
 * Phone control, through Android's accessibility service: while the owner keeps it on (Settings → Accessibility → Hive),
 * this phone is one of Hive's devices, and agents see and use its screen. Android, unlike iOS, lets one app do this for
 * every app, so the phone runs its own node (Node) and the server needs nothing phone-specific.
 */
class Control : AccessibilityService(), Device {
    private var node: Node? = null
    private val shots = Executors.newSingleThreadExecutor()

    override fun onServiceConnected() {
        on = this
        Phone.init(this)
        node = Node(this) { tool, args -> Tools.call(this, tool, args) }.also { it.start() }
    }

    override fun onUnbind(intent: Intent?): Boolean {
        stop()
        return super.onUnbind(intent)
    }

    override fun onDestroy() { stop(); shots.shutdownNow(); super.onDestroy() }

    private fun stop() {
        node?.stop(); node = null
        if (on === this) on = null
        Node.status("Phone control is off.")
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}
    override fun onInterrupt() {}

    // --- Device ---

    override fun screenshot(): Shot {
        var lastError = 0
        repeat(4) {
            val done = CountDownLatch(1)
            val got = AtomicReference<Bitmap?>()
            takeScreenshot(Display.DEFAULT_DISPLAY, shots, object : TakeScreenshotCallback {
                override fun onSuccess(r: ScreenshotResult) {
                    val hw = Bitmap.wrapHardwareBuffer(r.hardwareBuffer, r.colorSpace)
                    got.set(hw?.copy(Bitmap.Config.ARGB_8888, false))
                    hw?.recycle(); r.hardwareBuffer.close()
                    done.countDown()
                }
                override fun onFailure(code: Int) { lastError = code; done.countDown() }
            })
            if (!done.await(10, TimeUnit.SECONDS)) throw IllegalStateException("The phone didn't take a screenshot in 10 s.")
            got.get()?.let { return encode(it) }
            // Android allows about three screenshots a second; wait and try again.
            if (lastError != ERROR_TAKE_SCREENSHOT_INTERVAL_TIME_SHORT) {
                throw IllegalStateException(if (lastError == ERROR_TAKE_SCREENSHOT_SECURE_WINDOW)
                    "This app blocks screenshots; use the list of what's on screen from android_screenshot's text instead."
                    else "The phone couldn't take a screenshot (error $lastError).")
            }
            Thread.sleep(400)
        }
        throw IllegalStateException("The phone kept refusing screenshots; try again in a moment.")
    }

    private fun encode(full: Bitmap): Shot {
        val scale = Tools.fit(full.width, full.height)
        val small = if (scale < 1.0) Bitmap.createScaledBitmap(full, (full.width * scale).toInt(), (full.height * scale).toInt(), true) else full
        val out = ByteArrayOutputStream()
        small.compress(Bitmap.CompressFormat.JPEG, 80, out)
        val shot = Shot(Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP), small.width, small.height, scale)
        if (small !== full) small.recycle()
        full.recycle()
        return shot
    }

    override fun elements(): List<Element> {
        val out = ArrayList<Element>()
        val roots = windows.mapNotNull { it.root }.ifEmpty { listOfNotNull(rootInActiveWindow) }
        for (r in roots) walk(r, out)
        return out
    }

    private fun walk(n: AccessibilityNodeInfo, out: MutableList<Element>) {
        if (out.size >= 200 || !n.isVisibleToUser) return
        val r = Rect().also { n.getBoundsInScreen(it) }
        if (!r.isEmpty) {
            Tools.elementOf(
                isPassword = n.isPassword,
                text = n.text?.toString(),
                contentDescription = n.contentDescription?.toString(),
                hintText = n.hintText?.toString(),
                editable = n.isEditable,
                checkable = n.isCheckable,
                checked = n.isChecked,
                clickable = n.isClickable || n.isLongClickable,
                x = r.centerX(),
                y = r.centerY(),
            )?.let { out += it }
        }
        for (i in 0 until n.childCount) n.getChild(i)?.let { walk(it, out) }
    }

    override fun locked() = (getSystemService(KEYGUARD_SERVICE) as KeyguardManager).isKeyguardLocked

    override fun app(): String = rootInActiveWindow?.packageName?.toString().orEmpty()

    override fun tap(x: Int, y: Int, holdMs: Long) = gesture(Path().apply { moveTo(x.toFloat(), y.toFloat()) }, holdMs)

    override fun swipe(x: Int, y: Int, toX: Int, toY: Int) =
        gesture(Path().apply { moveTo(x.toFloat(), y.toFloat()); lineTo(toX.toFloat(), toY.toFloat()) }, 300)

    private fun gesture(path: Path, ms: Long) {
        val done = CountDownLatch(1)
        var ok = false
        val g = GestureDescription.Builder().addStroke(GestureDescription.StrokeDescription(path, 0, ms)).build()
        val sent = dispatchGesture(g, object : GestureResultCallback() {
            override fun onCompleted(d: GestureDescription?) { ok = true; done.countDown() }
            override fun onCancelled(d: GestureDescription?) { done.countDown() }
        }, null)
        if (!sent || !done.await(ms + 5_000, TimeUnit.MILLISECONDS) || !ok)
            throw IllegalStateException("The phone didn't finish the gesture; take a screenshot to see where things are.")
    }

    /** Into the focused field: each line is added to what's there, and each '\n' presses Enter. */
    override fun type(text: String) {
        val field = findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
            ?: throw IllegalStateException("No text field is focused on the phone: tap one first.")
        text.split('\n').forEachIndexed { i, line ->
            if (i > 0 && !field.performAction(AccessibilityAction.ACTION_IME_ENTER.id))
                throw IllegalStateException("The field didn't accept Enter.")
            if (line.isNotEmpty()) {
                field.refresh()
                val now = if (field.isShowingHintText) "" else field.text?.toString().orEmpty()
                val args = Bundle().apply { putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, now + line) }
                if (!field.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args))
                    throw IllegalStateException("The focused field didn't take the text.")
            }
        }
    }

    @Suppress("DEPRECATION")
    override fun key(name: String) {
        val ok = when (name) {
            "home" -> performGlobalAction(GLOBAL_ACTION_HOME)
            "back" -> performGlobalAction(GLOBAL_ACTION_BACK)
            "recents" -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            "notifications" -> performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS)
            "wake" -> {
                (getSystemService(POWER_SERVICE) as PowerManager)
                    .newWakeLock(PowerManager.SCREEN_BRIGHT_WAKE_LOCK or PowerManager.ACQUIRE_CAUSES_WAKEUP, "hive:wake").acquire(5_000)
                true
            }
            else -> false
        }
        if (!ok) throw IllegalStateException("The phone didn't press $name.")
    }

    override fun openApp(name: String): String {
        val pm = packageManager
        val launch = pm.getLaunchIntentForPackage(name)?.let { it to name } ?: run {
            val apps = pm.queryIntentActivities(Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER), PackageManager.MATCH_ALL)
            val label = { r: android.content.pm.ResolveInfo -> r.loadLabel(pm).toString() }
            val hit = apps.firstOrNull { label(it).equals(name, true) } ?: apps.firstOrNull { label(it).contains(name, true) }
                ?: throw IllegalArgumentException("No app called \"$name\" is installed.")
            Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
                .setClassName(hit.activityInfo.packageName, hit.activityInfo.name) to "${label(hit)} (${hit.activityInfo.packageName})"
        }
        startActivity(launch.first.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED))
        return launch.second
    }

    companion object {
        /** The running service, while phone control is on. */
        @Volatile var on: Control? = null
            private set
    }
}
