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

/** Where this phone's Hive is (`iroh://<endpoint_id>` or direct URL) and its bearer token from `POST /api/pair`. */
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

    fun server(c: Context): String = prefs(c).getString("server", null) ?: ""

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
            c.connectTimeout = 20_000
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

    /** Pair this phone using a `hive://<id>#<code>` P2P ticket (or direct HTTP/HTTPS URL), returning `(canonicalServer, token)`. */
    fun pair(ctx: Context, rawTicket: String, name: String): Pair<String, String> {
        val raw = rawTicket.trim()
        val ticket = P2p.parseTicket(raw)
        val (canonical, base, code) = if (ticket != null) {
            if (ticket.code.isEmpty()) {
                throw IllegalArgumentException("Include the pairing code from Hive → Devices (hive://<id>#<code>).")
            }
            val proxy = P2p.ensureProxy(ctx, ticket.endpointId)
            Triple("iroh://${ticket.endpointId}", proxy, ticket.code)
        } else if (raw.startsWith("http://", true) || raw.startsWith("https://", true)) {
            val base = raw.substringBefore('#').trimEnd('/')
            val code = if (raw.contains('#')) raw.substringAfter('#').removePrefix("code=").trim() else ""
            Triple(base, base, code)
        } else {
            throw IllegalArgumentException("Paste the hive:// pairing link from Hive → Devices.")
        }
        val payload = JSONObject().put("code", code).put("kind", "android").put("name", name)
        val (status, v) = call(base, null, "POST", "/api/pair", payload, 25)
        if (status == 200 && v.optString("token").isNotEmpty()) return canonical to v.getString("token")
        if (status == 403) throw IllegalStateException(v.optString("error").ifEmpty { "Invalid or expired pairing code. Get a fresh link from Hive → Devices." })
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
                val base = P2p.resolve(ctx, c.server)
                if (System.currentTimeMillis() - lastHello > 60_000) {
                    val (st, v) = Net.call(base, c.token, "POST", "/api/node/hello", hello(c), 25) { activeConn = it }
                    when (st) {
                        200 -> { lastHello = System.currentTimeMillis(); status("Connected to ${P2p.shortLabel(c.server)}") }
                        410 -> { follow(c, v.optString("moved_to")); continue }
                        401, 403 -> { status("Your Hive no longer knows this phone's key. Connect again in Hive."); Store.forget(ctx); continue }
                        else -> { status("Hive Server: ${v.optString("error").ifEmpty { "error $st" }}"); nap(10_000); continue }
                    }
                }
                val (st, job) = Net.call(base, c.token, "GET", "/api/node/next?id=${c.id}", null, 40) { activeConn = it }
                when (st) {
                    200 -> if (running) workers.execute { answer(c, base, job) }
                    204 -> {}
                    410 -> follow(c, job.optString("moved_to"))
                    else -> nap(5_000)
                }
            } catch (e: Exception) {
                if (!running) break
                status("Can't reach ${P2p.shortLabel(c.server)}. Reconnecting peer-to-peer…")
                lastHello = 0
                nap(10_000)
            }
        }
    }

    private fun answer(c: Conf, base: String, job: JSONObject) {
        val result = try {
            handle(job.optString("tool"), job.optJSONObject("args") ?: JSONObject())
        } catch (e: Exception) {
            JSONObject().put("error", e.message ?: e.toString())
        }
        val body = JSONObject().put("id", job.opt("id")).put("result", result)
        repeat(3) {
            if (runCatching { Net.call(base, c.token, "POST", "/api/node/result", body, 120).first < 500 }.getOrDefault(false)) return
            nap(2_000)
        }
    }

    /** The owner moved their Hive Server (README "Move your Hive Server"): follow the new P2P or HTTP address. */
    private fun follow(c: Conf, movedTo: String) {
        val next = movedTo.trim().trimEnd('/').takeIf { P2p.isP2p(it) || it.startsWith("http") } ?: return
        Store.save(ctx, next, c.token)
        status("Your Hive Server moved; connecting to ${P2p.shortLabel(next)}")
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
