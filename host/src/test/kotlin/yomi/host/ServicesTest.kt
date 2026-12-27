package yomi.host

import android.content.Context
import android.content.Intent
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class ServicesTest {
    private fun capture(block: (MutableList<String>) -> Unit) {
        val lines = mutableListOf<String>()
        val prev = Protocol.sink
        Protocol.sink = { lines += it }
        try {
            block(lines)
        } finally {
            Protocol.sink = prev
        }
    }

    @Test
    fun startsAndStopsTorrentServerService() {
        val ctx = Context()
        capture { lines ->
            val startIntent = Intent()
                .setClassName(ctx, "eu.kanade.tachiyomi.data.torrent.service.TorrentServerService")
                .setAction("start_torrent_server")
            assertNotNull(ctx.startService(startIntent))

            val stopActionIntent = Intent()
                .setClassName("app.yomi", "eu.kanade.tachiyomi.data.torrent.service.TorrentServerService")
                .setAction("stop_torrent_server")
            assertNotNull(ctx.startService(stopActionIntent))

            assertTrue(ctx.stopService(startIntent))

            assertEquals(
                listOf(
                    """{"service":"torrent_server","action":"start"}""",
                    """{"service":"torrent_server","action":"stop"}""",
                    """{"service":"torrent_server","action":"stop"}""",
                ),
                lines,
            )
        }
    }

    @Test
    fun ignoresUnknownServices() {
        val ctx = Context()
        capture { lines ->
            val other = Intent().setClassName(ctx, "com.example.UnrelatedService")
            assertNull(ctx.startService(other))
            assertFalse(ctx.stopService(other))
            assertTrue(lines.isEmpty())
        }
    }
}
