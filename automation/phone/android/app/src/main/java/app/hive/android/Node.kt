package app.hive.android

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.security.SecureRandom
import java.util.concurrent.Executors

/** Where every device gets each new build: GitHub builds one for every push to main (cloud/lib.rs RELEASES). */
const val RELEASES = "https://github.com/agenticaiuw/hive/releases/download/latest"

/** The Hive Server's name on the owner's tailnet (cloud/tailnet/main.go), which the Tailscale app resolves by itself. */
const val DEFAULT_SERVER = "http://hive"

/** Where this phone's Hive is and its key: what `POST /api/pair/tailnet` gave it. */
data class Conf(val server: String, val token: String, val id: String)

object Store {
    private fun prefs(c: Context) = c.getSharedPreferences("hive", Context.MODE_PRIVATE)

    fun load(c: Context): Conf? {
        val p = prefs(c)
        val server = p.getString("server", null) ?: return null
        val token = p.getString("token", null) ?: return null
        return Conf(server, token, id(c))
    }

    fun save(c: Context, server: String, token: String) {
        prefs(c).edit().putString("server", server.trimEnd('/')).putString("token", token).apply()
    }

    fun forget(c: Context) { prefs(c).edit().remove("token").apply() }

    fun server(c: Context): String = prefs(c).getString("server", null) ?: DEFAULT_SERVER

    /** This phone's node id (`android-<hex>`), made once so a renamed phone stays the same node (protocol stable_id). */
    fun id(c: Context): String {
        val p = prefs(c)
        p.getString("id", null)?.let { return it }
        val b = ByteArray(6).also { SecureRandom().nextBytes(it) }
        val id = "android-" + b.joinToString("") { "%02x".format(it) }
        p.edit().putString("id", id).apply()
        return id
    }
}

object Net {
    /** One protocol call: its status and JSON body (`{}` when there's none). Throws only when the server can't be reached. */
    fun call(
        server: String,
        token: String?,
        method: String,
        path: String,
        body: JSONObject?,
        secs: Int,
        onOpen: ((HttpURLConnection?) -> Unit)? = null,
    ): Pair<Int, JSONObject> {
        val c = URL(server.trimEnd('/') + path).openConnection() as HttpURLConnection
        onOpen?.invoke(c)
        try {
            c.requestMethod = method
            c.connectTimeout = 15_000
            c.readTimeout = secs * 1000
            token?.let { c.setRequestProperty("Authorization", "Bearer $it") }
            if (body != null) {
                c.doOutput = true
                c.setRequestProperty("Content-Type", "application/json")
                c.outputStream.use { it.write(body.toString().toByteArray()) }
            }
            val status = c.responseCode
            val text = (if (status >= 400) c.errorStream else c.inputStream)?.bufferedReader()?.use { it.readText() } ?: ""
            return status to (runCatching { JSONObject(text) }.getOrNull() ?: JSONObject())
        } finally {
            onOpen?.invoke(null)
            c.disconnect()
        }
    }

    /** Join the owner's Hive once, from a phone signed in to the same Tailscale account as the server. */
    fun pair(server: String, name: String): String {
        val (status, v) = call(server, null, "POST", "/api/pair/tailnet", JSONObject().put("kind", "android").put("name", name), 20)
        if (status == 200 && v.optString("token").isNotEmpty()) return v.getString("token")
        if (status == 403) throw IllegalStateException("Your Hive Server didn't recognize this phone. Sign in to the Tailscale app here with the same account as your Hive Server.")
        throw IllegalStateException(v.optString("error").ifEmpty { "Your Hive Server answered $status." })
    }
}

/**
 * Serves the phone as one of Hive's devices (cloud/lib.rs): hello every minute with its tools, take calls, answer
 * each on its own thread. `handle` runs a tool and returns `{text, images?}`; whatever it throws is the call's `{error}`.
 */
class Node(private val ctx: Context, private val handle: (String, JSONObject) -> JSONObject) {
    @Volatile private var running = false
    @Volatile private var activeConn: HttpURLConnection? = null
    @Volatile private var thread: Thread? = null
    private val workers = Executors.newCachedThreadPool()

    fun start() {
        if (running) return
        running = true
        thread = Thread({ loop() }, "hive-node").also { it.start() }
    }

    fun stop() {
        running = false
        activeConn?.disconnect()
        activeConn = null
        thread?.interrupt()
        thread = null
        workers.shutdownNow()
    }

    private fun hello(c: Conf) = JSONObject()
        .put("id", c.id).put("kind", "android").put("name", Phone.name()).put("version", BuildConfig.HIVE_VERSION)
        .put("notes", Tools.NOTES).put("tools", Tools.declarations())

    private fun loop() {
        var lastHello = 0L
        while (running) {
            val c = Store.load(ctx)
            if (c == null) { status("Not connected to a Hive yet."); nap(5_000); continue }
            try {
                if (System.currentTimeMillis() - lastHello > 60_000) {
                    val (st, v) = Net.call(c.server, c.token, "POST", "/api/node/hello", hello(c), 20) { activeConn = it }
                    when (st) {
                        200 -> { lastHello = System.currentTimeMillis(); status("Connected to ${c.server}") }
                        410 -> { follow(c, v.optString("moved_to")); continue }
                        401, 403 -> { status("Your Hive no longer knows this phone's key. Connect again in Hive."); Store.forget(ctx); continue }
                        else -> { status("Hive Server: ${v.optString("error").ifEmpty { "error $st" }}"); nap(10_000); continue }
                    }
                }
                val (st, job) = Net.call(c.server, c.token, "GET", "/api/node/next?id=${c.id}", null, 40) { activeConn = it }
                when (st) {
                    200 -> if (running) workers.execute { answer(c, job) }
                    204 -> {}
                    410 -> follow(c, job.optString("moved_to"))
                    else -> nap(5_000)
                }
            } catch (e: Exception) {
                if (!running) break
                status("Can't reach ${c.server}. Is the Tailscale app on and signed in?")
                lastHello = 0
                nap(10_000)
            }
        }
    }

    private fun answer(c: Conf, job: JSONObject) {
        val result = try {
            handle(job.optString("tool"), job.optJSONObject("args") ?: JSONObject())
        } catch (e: Exception) {
            JSONObject().put("error", e.message ?: e.toString())
        }
        val body = JSONObject().put("id", job.opt("id")).put("result", result)
        repeat(3) {
            if (runCatching { Net.call(c.server, c.token, "POST", "/api/node/result", body, 120).first < 500 }.getOrDefault(false)) return
            nap(2_000)
        }
    }

    /** The owner moved their Hive Server (README "Move your Hive Server"): use the new one, or find it by name again. */
    private fun follow(c: Conf, movedTo: String) {
        val next = movedTo.trim().trimEnd('/').takeIf { it.startsWith("http") } ?: DEFAULT_SERVER
        Store.save(ctx, next, c.token)
        status("Your Hive Server moved; connecting to $next")
    }

    private fun nap(ms: Long) = runCatching { Thread.sleep(ms) }

    companion object {
        @Volatile var status: String = "Phone control is off."
            private set
        fun status(s: String) { status = s }
    }
}

/** A JSON array of the given objects (org.json has no varargs constructor). */
fun jsonArray(vararg items: Any): JSONArray = JSONArray().apply { items.forEach { put(it) } }
