package eu.kanade.tachiyomi.network

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.ByteArrayOutputStream
import java.net.InetAddress

class DohDnsTest {
    @Test
    fun `encodeDnsQuery produces valid RFC 1035 wire query`() {
        val aQuery = encodeDnsQuery("example.com", 1)
        val expectedHeader = byteArrayOf(0, 0, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0)
        val expectedQuestion = byteArrayOf(
            7, 'e'.code.toByte(), 'x'.code.toByte(), 'a'.code.toByte(), 'm'.code.toByte(), 'p'.code.toByte(), 'l'.code.toByte(), 'e'.code.toByte(),
            3, 'c'.code.toByte(), 'o'.code.toByte(), 'm'.code.toByte(),
            0,
            0, 1, // QTYPE A
            0, 1, // QCLASS IN
        )
        assertEquals((expectedHeader + expectedQuestion).toList(), aQuery.toList())

        val aaaaQuery = encodeDnsQuery("example.com", 28)
        assertEquals(28, aaaaQuery[aaaaQuery.size - 3].toInt() and 0xFF)
    }

    @Test
    fun `decodeDnsAnswers parses A and AAAA with compression and skips CNAME`() {
        val out = ByteArrayOutputStream()
        // Header: ID=0, Flags=0x8180 (response, noerror), QD=1, AN=3, NS=0, AR=0
        out.write(byteArrayOf(0, 0, 0x81.toByte(), 0x80.toByte(), 0, 1, 0, 3, 0, 0, 0, 0))
        // Question: example.com A IN (starts at offset 12)
        out.write(byteArrayOf(7, 'e'.code.toByte(), 'x'.code.toByte(), 'a'.code.toByte(), 'm'.code.toByte(), 'p'.code.toByte(), 'l'.code.toByte(), 'e'.code.toByte(), 3, 'c'.code.toByte(), 'o'.code.toByte(), 'm'.code.toByte(), 0, 0, 1, 0, 1))
        // Answer 1: CNAME (type 5) with compression pointer 0xC00C, rdlen=2 (0xC00C)
        out.write(byteArrayOf(0xC0.toByte(), 0x0C, 0, 5, 0, 1, 0, 0, 0, 60, 0, 2, 0xC0.toByte(), 0x0C))
        // Answer 2: A record 93.184.216.34
        out.write(byteArrayOf(0xC0.toByte(), 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 93, 184.toByte(), 216.toByte(), 34))
        // Answer 3: AAAA record 2606:2800:220:1:248:1893:25c8:1946
        val v6 = InetAddress.getByName("2606:2800:220:1:248:1893:25c8:1946").address
        out.write(byteArrayOf(0xC0.toByte(), 0x0C, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16))
        out.write(v6)

        val parsed = decodeDnsAnswers(out.toByteArray())
        assertEquals(2, parsed.size)
        assertEquals("93.184.216.34", parsed[0].hostAddress)
        assertEquals(InetAddress.getByName("2606:2800:220:1:248:1893:25c8:1946"), parsed[1])
    }

    @Test
    fun `decodeDnsAnswers handles NXDOMAIN and truncated packets safely`() {
        val nxdomain = byteArrayOf(0, 0, 0x81.toByte(), 0x83.toByte(), 0, 0, 0, 0, 0, 0, 0, 0)
        assertTrue(decodeDnsAnswers(nxdomain).isEmpty())
        assertTrue(decodeDnsAnswers(byteArrayOf(0, 1, 2)).isEmpty())
    }

    @Test
    fun `SwitchableDns falls back to system DNS when cleared`() {
        val dns = SwitchableDns()
        dns.configure("https://cloudflare-dns.com/dns-query", listOf("1.1.1.1"))
        dns.configure("", emptyList())
        val addrs = dns.lookup("127.0.0.1")
        assertTrue(addrs.isNotEmpty())
        assertEquals("127.0.0.1", addrs.first().hostAddress)
    }
}
