package app.hive.android

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/** A phone with a 1080×2400 screen whose screenshots come back at half size; it records what it was asked to do. */
class FakePhone : Device {
    val did = mutableListOf<String>()
    var isLocked = false
    override fun screenshot() = Shot("AAAA", 540, 1200, 0.5)
    override fun elements() = listOf(Element("Search", "button", 540, 210), Element("", "text", 1, 1), Element("Line one\nline two", "text", 100, 1000))
    override fun locked() = isLocked
    override fun app() = "com.android.chrome"
    override fun tap(x: Int, y: Int, holdMs: Long) { did += "tap $x $y $holdMs" }
    override fun swipe(x: Int, y: Int, toX: Int, toY: Int) { did += "swipe $x $y $toX $toY" }
    override fun type(text: String) { did += "type $text" }
    override fun key(name: String) { did += "key $name" }
    override fun openApp(name: String): String { did += "open $name"; return "Chrome (com.android.chrome)" }
}

class ToolsTest {
    private fun args(vararg kv: Pair<String, Any>) = JSONObject().apply { kv.forEach { put(it.first, it.second) } }

    @Test fun declares_three_tools_that_share_the_touch_lock() {
        val tools = Tools.declarations()
        val names = (0 until tools.length()).map { tools.getJSONObject(it).getString("name") }
        assertEquals(listOf("android_screenshot", "android_input", "android_open_app"), names)
        for (i in 0 until tools.length()) {
            val t = tools.getJSONObject(i)
            assertEquals("touch", t.getString("lock"))
            assertEquals("object", t.getJSONObject("inputSchema").getString("type"))
            assertFalse(t.getJSONObject("inputSchema").getBoolean("additionalProperties"))
        }
    }

    @Test fun taps_where_the_agent_saw_it_in_the_screenshot() {
        val p = FakePhone()
        val r = Tools.call(p, "android_input", args("action" to "tap", "x" to 270, "y" to 105))
        assertEquals("tap 540 210 60", p.did.single())
        assertTrue(r.getString("text").startsWith("Tapped."))
        assertTrue(r.getJSONArray("images").getString(0).startsWith("data:image/jpeg;base64,"))
    }

    @Test fun swipes_and_long_presses_in_screen_pixels() {
        val p = FakePhone()
        Tools.call(p, "android_input", args("action" to "swipe", "x" to 270, "y" to 1000, "to_x" to 270, "to_y" to 200))
        Tools.call(p, "android_input", args("action" to "long_press", "x" to 10, "y" to 10))
        assertEquals(listOf("swipe 540 2000 540 400", "tap 20 20 800"), p.did)
    }

    @Test fun refuses_bad_calls_in_words_and_does_nothing() {
        val p = FakePhone()
        for (a in listOf(args("action" to "tap", "x" to 1), args("action" to "dance"), args("action" to "key", "key" to "power"))) {
            try { Tools.call(p, "android_input", a); fail("should refuse $a") } catch (e: IllegalArgumentException) { assertTrue(e.message!!.isNotEmpty()) }
        }
        try { Tools.call(p, "phone_tap", JSONObject()); fail() } catch (e: IllegalArgumentException) {}
        assertTrue(p.did.isEmpty())
    }

    @Test fun opens_apps_only_when_unlocked() {
        val p = FakePhone()
        assertTrue(Tools.call(p, "android_open_app", args("app" to "Chrome")).getString("text").startsWith("Opened Chrome (com.android.chrome)."))
        p.isLocked = true
        try { Tools.call(p, "android_open_app", args("app" to "Chrome")); fail() } catch (e: IllegalStateException) {}
        assertEquals(listOf("open Chrome"), p.did)
    }

    @Test fun describes_the_screen_in_screenshot_pixels() {
        val p = FakePhone()
        val text = Tools.describe("The phone's screen.", p.screenshot(), false, "com.android.chrome", p.elements())
        assertEquals("The phone's screen. Screenshot 540x1200, in com.android.chrome.\nOn screen (x, y in the screenshot):\n" +
            "- button \"Search\" at (270, 105)\n- text \"Line one line two\" at (50, 500)", text)
    }

    @Test fun shrinks_big_screens_and_never_enlarges_small_ones() {
        assertEquals(1600.0 / 2400, Tools.fit(1080, 2400), 1e-9)
        assertEquals(1.0, Tools.fit(720, 1280), 1e-9)
        assertEquals(540, Tools.toScreen(360.0, 1600.0 / 2400))
    }

    @Test fun redacts_password_fields_without_leaking_text() {
        val withHint = Tools.elementOf(true, "s3cr3t!", null, "Password", true, false, false, true, 100, 200)
        assertEquals(Element("[password: Password]", "password", 100, 200), withHint)
        val noHint = Tools.elementOf(true, "s3cr3t!", null, null, true, false, false, false, 50, 60)
        assertEquals(Element("[password]", "password", 50, 60), noHint)
        val plain = Tools.elementOf(false, "Search", null, null, false, false, false, true, 10, 20)
        assertEquals(Element("Search", "button", 10, 20), plain)
    }

    @Test fun updates_only_to_a_different_published_build() {
        assertTrue(Update.newer("abcdef123456", "123456abcdef"))
        assertFalse(Update.newer("abcdef123456", "abcdef1"))
        assertFalse(Update.newer("abcdef1", "abcdef123456"))
        assertFalse(Update.newer("abcdef123456", "dev"))
        assertFalse(Update.newer("", "123456abcdef"))
        assertTrue(Update.shouldCheck(true, "abcdef123456", "123456abcdef"))
        assertFalse(Update.shouldCheck(false, "abcdef123456", "123456abcdef"))
    }

    @Test fun parses_https_pairing_links_and_labels() {
        val edge = "https://hive-edge.example.workers.dev"
        assertEquals(edge to "secret123456", Net.parseLink("$edge#secret123456"))
        assertEquals(edge to "abc", Net.parseLink("$edge?code=abc"))
        assertEquals("http://127.0.0.1:8790" to "", Net.parseLink("http://127.0.0.1:8790"))
        assertEquals(null, Net.parseLink("hive://short#code"))
        assertEquals(null, Net.parseLink("ftp://hive.example.com"))
        assertEquals("hive-edge.example.workers.dev", Net.shortLabel(edge))
    }
}
