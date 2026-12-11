package app.hive.android

import android.content.Context
import computer.iroh.BiStream
import computer.iroh.Connection
import computer.iroh.Endpoint
import computer.iroh.EndpointAddr
import computer.iroh.EndpointBuilder
import computer.iroh.EndpointId
import computer.iroh.IrohAndroid
import computer.iroh.SecretKey
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket

/**
 * Native Iroh QUIC P2P client (`ALPN = "hive/http/1"`) with a local loopback TCP proxy (`127.0.0.1:<port>`).
 * Both the Android background node and the WebView dashboard speak plain HTTP to loopback while Iroh encrypts
 * traffic end-to-end to the Hive Server's Ed25519 key with zero accounts or VPN profiles.
 */
object P2p {
    private val ALPN = "hive/http/1".toByteArray(Charsets.UTF_8)
    private val HEX64 = Regex("^[0-9a-f]{64}$")

    data class Ticket(val endpointId: String, val code: String)

    /** Parse `hive://<id>#<code>`, `hive://<id>?code=<code>`, `iroh://<id>`, or a bare 64-hex EndpointId. */
    fun parseTicket(raw: String): Ticket? {
        val s = raw.trim()
        val rest = when {
            s.startsWith("hive://", ignoreCase = true) -> s.substring(7)
            s.startsWith("iroh://", ignoreCase = true) -> s.substring(7)
            else -> s
        }
        val (host, code) = when {
            rest.contains('#') -> rest.substringBefore('#') to rest.substringAfter('#').trim()
            rest.contains('?') -> {
                val h = rest.substringBefore('?')
                val c = rest.substringAfter('?').split('&')
                    .firstOrNull { it.startsWith("code=") }?.substringAfter("code=")?.trim().orEmpty()
                h to c
            }
            else -> rest to ""
        }
        val id = host.trimEnd('/').lowercase()
        if (!HEX64.matches(id)) return null
        return Ticket(id, code)
    }

    fun isP2p(server: String): Boolean = parseTicket(server) != null

    fun shortLabel(server: String): String {
        val t = parseTicket(server)
        if (t != null) return "iroh:${t.endpointId.take(8)}…"
        return server.removePrefix("https://").removePrefix("http://").substringBefore('/')
    }

    private val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
    private val lock = Any()
    private val connMutex = Mutex()
    @Volatile private var androidInstalled = false
    @Volatile private var endpoint: Endpoint? = null
    @Volatile private var activeId: String? = null
    @Volatile private var activePort: Int = 0
    @Volatile private var serverSocket: ServerSocket? = null
    @Volatile private var cachedConn: Connection? = null

    /** Resolves an `iroh://...` peer to its local loopback HTTP proxy URL, or returns direct HTTP/HTTPS URLs unchanged. */
    fun resolve(ctx: Context, server: String): String {
        val t = parseTicket(server) ?: return server.trimEnd('/')
        return ensureProxy(ctx, t.endpointId)
    }

    /** Ensures a local loopback proxy forwarding to `endpointId` over Iroh QUIC is listening and returns its base URL. */
    fun ensureProxy(ctx: Context, endpointId: String): String {
        val id = endpointId.trim().lowercase()
        synchronized(lock) {
            if (activeId == id && activePort > 0 && serverSocket?.isClosed == false) {
                return "http://127.0.0.1:$activePort"
            }
            if (!androidInstalled) {
                IrohAndroid.installAndroidContext(ctx.applicationContext)
                androidInstalled = true
            }
            val ep = endpoint ?: runBlocking(Dispatchers.IO) {
                val keyFile = File(ctx.applicationContext.filesDir, "p2p.key")
                val keyBytes = if (keyFile.isFile && keyFile.length() == 32L) {
                    keyFile.readBytes()
                } else {
                    SecretKey.generate().toBytes().also { keyFile.writeBytes(it) }
                }
                val builder = EndpointBuilder()
                builder.applyN0()
                builder.secretKey(keyBytes)
                builder.bind()
            }.also { endpoint = it }

            runCatching { serverSocket?.close() }
            runCatching { cachedConn?.close() }
            cachedConn = null

            val srv = ServerSocket(0, 50, InetAddress.getLoopbackAddress())
            val port = srv.localPort
            serverSocket = srv
            activeId = id
            activePort = port

            val remote = EndpointAddr(EndpointId.fromString(id), null, emptyList())
            scope.launch { acceptLoop(srv, ep, remote) }
            return "http://127.0.0.1:$port"
        }
    }

    private suspend fun openStream(ep: Endpoint, remote: EndpointAddr): BiStream {
        repeat(2) { attempt ->
            val conn = connMutex.withLock {
                val existing = cachedConn
                if (existing != null && existing.closeReason() == null) {
                    existing
                } else {
                    ep.connect(remote, ALPN).also { cachedConn = it }
                }
            }
            try {
                return conn.openBi()
            } catch (e: Exception) {
                connMutex.withLock { if (cachedConn === conn) cachedConn = null }
                if (attempt == 1) throw e
            }
        }
        throw IllegalStateException("P2P stream failed")
    }

    private fun acceptLoop(srv: ServerSocket, ep: Endpoint, remote: EndpointAddr) {
        while (!srv.isClosed) {
            val sock = try {
                srv.accept()
            } catch (_: Exception) {
                break
            }
            scope.launch { bridge(sock, ep, remote) }
        }
    }

    private suspend fun bridge(sock: Socket, ep: Endpoint, remote: EndpointAddr) {
        sock.use { s ->
            val bi = try {
                openStream(ep, remote)
            } catch (_: Exception) {
                return
            }
            val send = bi.send()
            val recv = bi.recv()
            try {
                coroutineScope {
                    launch(Dispatchers.IO) {
                        val buf = ByteArray(16384)
                        val input = s.getInputStream()
                        try {
                            while (true) {
                                val n = input.read(buf)
                                if (n <= 0) break
                                send.writeAll(if (n == buf.size) buf.copyOf() else buf.copyOf(n))
                            }
                        } catch (_: Exception) {
                        } finally {
                            runCatching { send.finish() }
                            runCatching { send.stopped() }
                        }
                    }
                    launch(Dispatchers.IO) {
                        val output = s.getOutputStream()
                        try {
                            while (true) {
                                val chunk = recv.read(16384u)
                                if (chunk.isEmpty()) break
                                output.write(chunk)
                                output.flush()
                            }
                        } catch (_: Exception) {
                        } finally {
                            runCatching { s.shutdownOutput() }
                        }
                    }
                }
            } finally {
                runCatching { send.close() }
                runCatching { recv.close() }
                runCatching { bi.close() }
            }
        }
    }
}
