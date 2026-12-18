package app.hive.android

import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt

/** What's on the screen that an agent might use: its words, what it is, and its centre in screen pixels. */
data class Element(val label: String, val kind: String, val x: Int, val y: Int)

/** A screenshot as sent to agents: a JPEG at `width`×`height`, which is the screen's pixels times `scale`. */
class Shot(val jpegBase64: String, val width: Int, val height: Int, val scale: Double)

/** The phone, as the tools need it (Control is the real one; tests use a fake). Coordinates are screen pixels. */
interface Device {
    fun screenshot(): Shot
    fun elements(): List<Element>
    fun locked(): Boolean
    fun app(): String
    fun tap(x: Int, y: Int, holdMs: Long)
    fun swipe(x: Int, y: Int, toX: Int, toY: Int)
    fun type(text: String)
    fun key(name: String)
    /** Opens an app by package or home-screen name, and says which one it opened. */
    fun openApp(name: String): String
}

object Tools {
    const val NOTES = "The owner's Android phone: android_* tools. One agent at a time touches it. If it's locked with a PIN " +
        "or pattern, stop and ask the owner to unlock it."
    val KEYS = listOf("home", "back", "recents", "notifications", "wake")

    private fun tool(name: String, description: String, props: JSONObject, required: List<String>) = JSONObject()
        .put("name", name).put("description", description)
        .put("inputSchema", JSONObject().put("type", "object").put("properties", props)
            .put("required", JSONArray(required)).put("additionalProperties", false))
        .put("lock", "touch").put("timeout", 120)

    private fun s(d: String) = JSONObject().put("type", "string").put("description", d)
    private fun n(d: String) = JSONObject().put("type", "number").put("description", d)

    /** The phone's tools, kept few like the iPhone's (automation/phone/lib.rs): see, act, open. */
    fun declarations(): JSONArray = jsonArray(
        tool("android_screenshot", "See the Android phone's screen, with a list of the text, buttons and fields on it and " +
            "where they are. x/y in android_input are pixels in this image.", JSONObject(), listOf()),
        tool("android_input", "Use the Android phone's screen: action=tap(x,y), long_press(x,y), swipe(x,y,to_x,to_y), " +
            "type(text; into the focused field, '\\n' presses Enter), or key(key=${KEYS.joinToString("|")}). Returns a fresh screenshot.",
            JSONObject().put("action", s("tap, long_press, swipe, type, or key"))
                .put("x", n("x in the latest screenshot (tap/long_press/swipe)")).put("y", n("y in the latest screenshot (tap/long_press/swipe)"))
                .put("to_x", n("end x (swipe)")).put("to_y", n("end y (swipe)"))
                .put("text", s("Text to type (type)")).put("key", s(KEYS.joinToString(", ") + " (key)")),
            listOf("action")),
        tool("android_open_app", "Open an Android app by its package (com.android.chrome) or the name on the home screen (Chrome).",
            JSONObject().put("app", s("Package or app name")), listOf("app")),
    )

    @Volatile private var scale: Double? = null

    /** Runs one tool call on `d`: `{text, images?}`, or throws with what went wrong in words. */
    fun call(d: Device, tool: String, a: JSONObject): JSONObject {
        fun num(k: String): Double {
            if (!a.has(k)) throw IllegalArgumentException("$k is missing.")
            return a.getDouble(k)
        }
        fun point(xk: String, yk: String): Pair<Int, Int> {
            val s = scale ?: d.screenshot().scale.also { scale = it }
            return toScreen(num(xk), s) to toScreen(num(yk), s)
        }
        fun after(what: String): JSONObject { Thread.sleep(600); return see(d, what) }

        return when (tool) {
            "android_screenshot" -> see(d, "The phone's screen.")
            "android_input" -> when (val action = a.optString("action")) {
                "tap", "long_press" -> {
                    val (x, y) = point("x", "y")
                    d.tap(x, y, if (action == "tap") 60 else 800)
                    after(if (action == "tap") "Tapped." else "Long-pressed.")
                }
                "swipe" -> {
                    val (x, y) = point("x", "y")
                    val (tx, ty) = point("to_x", "to_y")
                    d.swipe(x, y, tx, ty)
                    after("Swiped.")
                }
                "type" -> { d.type(a.optString("text")); after("Typed.") }
                "key" -> {
                    val k = a.optString("key")
                    if (k !in KEYS) throw IllegalArgumentException("key must be one of ${KEYS.joinToString(", ")}.")
                    d.key(k)
                    after("Pressed $k.")
                }
                else -> throw IllegalArgumentException("action must be tap, long_press, swipe, type or key, not \"$action\".")
            }
            "android_open_app" -> {
                if (d.locked()) throw IllegalStateException("The phone is locked; the owner unlocks it first.")
                after("Opened ${d.openApp(a.optString("app"))}.")
            }
            else -> throw IllegalArgumentException("no Android tool $tool")
        }
    }

    private fun see(d: Device, what: String): JSONObject {
        val shot = d.screenshot()
        scale = shot.scale
        val text = describe(what, shot, d.locked(), d.app(), d.elements())
        return JSONObject().put("text", text).put("images", jsonArray("data:image/jpeg;base64," + shot.jpegBase64))
    }

    /** A point in the screenshot an agent saw, in screen pixels. */
    fun toScreen(v: Double, scale: Double): Int = (v / scale).roundToInt()

    /** The screenshot's words: what happened, the screen's state, and up to 80 things on it in screenshot pixels. */
    fun describe(what: String, shot: Shot, locked: Boolean, app: String, elements: List<Element>): String {
        val b = StringBuilder("$what Screenshot ${shot.width}x${shot.height}")
        if (locked) b.append(", locked")
        if (app.isNotEmpty()) b.append(", in $app")
        b.append('.')
        val seen = elements.filter { it.label.isNotBlank() }.take(80)
        if (seen.isNotEmpty()) b.append("\nOn screen (x, y in the screenshot):")
        for (e in seen) {
            val label = e.label.replace('\n', ' ').trim().let { if (it.length > 60) it.take(60) + "…" else it }
            b.append("\n- ${e.kind} \"$label\" at (${(e.x * shot.scale).roundToInt()}, ${(e.y * shot.scale).roundToInt()})")
        }
        return b.toString()
    }

    /** Maps an accessibility node to an agent-safe Element, redacting password fields so secrets never leak. */
    fun elementOf(
        isPassword: Boolean,
        text: String?,
        contentDescription: String?,
        hintText: String?,
        editable: Boolean,
        checkable: Boolean,
        checked: Boolean,
        clickable: Boolean,
        x: Int,
        y: Int,
    ): Element? {
        if (isPassword) {
            val hint = (hintText ?: contentDescription)?.trim()?.takeIf { it.isNotEmpty() }
            val label = if (hint != null) "[password: $hint]" else "[password]"
            return Element(label, "password", x, y)
        }
        val label = (text ?: contentDescription ?: if (editable) hintText else null).orEmpty()
        if (label.isBlank()) return null
        val kind = when {
            editable -> "field"
            checkable -> if (checked) "checked" else "unchecked"
            clickable -> "button"
            else -> "text"
        }
        return Element(label, kind, x, y)
    }

    /** How much to shrink a w×h screen so its long side is at most `max` pixels (never enlarges). */
    fun fit(w: Int, h: Int, max: Int = 1600): Double = minOf(1.0, max.toDouble() / maxOf(w, h))
}
