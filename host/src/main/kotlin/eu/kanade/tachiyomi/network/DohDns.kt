package eu.kanade.tachiyomi.network

import okhttp3.Dns
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.ByteArrayOutputStream
import java.net.InetAddress
import java.net.UnknownHostException
import java.util.concurrent.TimeUnit

/**
 * Runtime-switchable OkHttp Dns implementation that forwards lookups to an RFC 8484 DoH endpoint
 * when configured, or falls back cleanly to system DNS otherwise.
 */
class SwitchableDns : Dns {
    @Volatile
    private var delegate: Dns = Dns.SYSTEM

    fun configure(url: String?, bootstrapIps: List<String>) {
        val raw = url?.trim().orEmpty()
        if (raw.isEmpty()) {
            delegate = Dns.SYSTEM
            return
        }
        val dohUrl = raw.toHttpUrlOrNull()
        if (dohUrl == null) {
            System.err.println("Invalid DoH URL, falling back to system DNS: $raw")
            delegate = Dns.SYSTEM
            return
        }
        val parsedBootstrap = bootstrapIps.mapNotNull { ip ->
            val trimmed = ip.trim()
            if (trimmed.isEmpty()) null else runCatching { InetAddress.getByName(trimmed) }.getOrNull()
        }
        val bootstrapClient = OkHttpClient.Builder()
            .connectTimeout(10, TimeUnit.SECONDS)
            .readTimeout(10, TimeUnit.SECONDS)
            .callTimeout(10, TimeUnit.SECONDS)
            .apply {
                if (parsedBootstrap.isNotEmpty()) {
                    dns(object : Dns {
                        override fun lookup(hostname: String): List<InetAddress> =
                            if (hostname.equals(dohUrl.host, ignoreCase = true)) parsedBootstrap else Dns.SYSTEM.lookup(hostname)
                    })
                }
            }
            .build()
        delegate = DohDns(dohUrl, bootstrapClient)
    }

    override fun lookup(hostname: String): List<InetAddress> = delegate.lookup(hostname)
}

internal class DohDns(
    private val url: HttpUrl,
    private val client: OkHttpClient,
) : Dns {
    override fun lookup(hostname: String): List<InetAddress> {
        if (isIpLiteral(hostname)) {
            return InetAddress.getAllByName(hostname).toList()
        }
        val results = mutableListOf<InetAddress>()
        var lastError: Throwable? = null
        for (qtype in intArrayOf(1, 28)) {
            try {
                results += query(hostname, qtype)
            } catch (t: Throwable) {
                lastError = t
            }
        }
        if (results.isEmpty()) {
            val ex = UnknownHostException("DoH lookup failed for $hostname")
            if (lastError != null) ex.initCause(lastError)
            throw ex
        }
        return results
    }

    private fun query(hostname: String, qtype: Int): List<InetAddress> {
        val wire = encodeDnsQuery(hostname, qtype)
        val body = wire.toRequestBody(DNS_MESSAGE)
        val req = Request.Builder()
            .url(url)
            .post(body)
            .header("Accept", DNS_MESSAGE_TYPE)
            .build()
        client.newCall(req).execute().use { res ->
            if (!res.isSuccessful) {
                throw UnknownHostException("DoH HTTP ${res.code} for $hostname")
            }
            val bytes = res.body.bytes()
            return decodeDnsAnswers(bytes)
        }
    }

    companion object {
        private const val DNS_MESSAGE_TYPE = "application/dns-message"
        private val DNS_MESSAGE = DNS_MESSAGE_TYPE.toMediaType()
    }
}

internal fun isIpLiteral(host: String): Boolean {
    if (host.contains(':')) return true
    val parts = host.split('.')
    if (parts.size != 4) return false
    return parts.all { p -> p.toIntOrNull()?.let { it in 0..255 } == true }
}

internal fun encodeDnsQuery(hostname: String, qtype: Int): ByteArray {
    val out = ByteArrayOutputStream(64)
    // Header: ID=0, Flags=0x0100 (RD=1), QDCOUNT=1, ANCOUNT=0, NSCOUNT=0, ARCOUNT=0
    out.write(byteArrayOf(0, 0, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0))
    for (label in hostname.trimEnd('.').split('.')) {
        if (label.isEmpty()) continue
        val bytes = label.toByteArray(Charsets.UTF_8)
        out.write(bytes.size and 0xFF)
        out.write(bytes)
    }
    out.write(0)
    out.write((qtype ushr 8) and 0xFF)
    out.write(qtype and 0xFF)
    // QCLASS = IN (1)
    out.write(0)
    out.write(1)
    return out.toByteArray()
}

internal fun decodeDnsAnswers(packet: ByteArray): List<InetAddress> {
    if (packet.size < 12) return emptyList()
    val rcode = packet[3].toInt() and 0x0F
    if (rcode != 0) return emptyList()

    val qdCount = u16(packet, 4)
    val anCount = u16(packet, 6)
    var offset = 12

    for (i in 0 until qdCount) {
        offset = skipDnsName(packet, offset)
        if (offset < 0 || offset + 4 > packet.size) return emptyList()
        offset += 4 // QTYPE + QCLASS
    }

    val addresses = mutableListOf<InetAddress>()
    for (i in 0 until anCount) {
        offset = skipDnsName(packet, offset)
        if (offset < 0 || offset + 10 > packet.size) break
        val rtype = u16(packet, offset)
        val rdLen = u16(packet, offset + 8)
        offset += 10
        if (offset + rdLen > packet.size) break
        if ((rtype == 1 && rdLen == 4) || (rtype == 28 && rdLen == 16)) {
            addresses += InetAddress.getByAddress(packet.copyOfRange(offset, offset + rdLen))
        }
        offset += rdLen
    }
    return addresses
}

private fun u16(b: ByteArray, offset: Int): Int =
    ((b[offset].toInt() and 0xFF) shl 8) or (b[offset + 1].toInt() and 0xFF)

private fun skipDnsName(packet: ByteArray, start: Int): Int {
    var pos = start
    while (pos < packet.size) {
        val len = packet[pos].toInt() and 0xFF
        if (len == 0) return pos + 1
        if ((len and 0xC0) == 0xC0) {
            return if (pos + 1 < packet.size) pos + 2 else -1
        }
        pos += 1 + len
    }
    return -1
}
