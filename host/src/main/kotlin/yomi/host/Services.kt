package yomi.host

import android.content.ComponentName
import android.content.Intent
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/** Forwards recognized Android service intents (such as Animetail's TorrentServerService) to the app. */
object Services {
    private const val ANIMETAIL_TORRENT_SERVICE = "eu.kanade.tachiyomi.data.torrent.service.TorrentServerService"
    private const val ACTION_STOP_TORRENT_SERVER = "stop_torrent_server"

    private fun isTorrentServerService(component: ComponentName?): Boolean {
        val cls = component?.className ?: return false
        return cls == ANIMETAIL_TORRENT_SERVICE || cls.endsWith(".TorrentServerService")
    }

    @JvmStatic
    fun startService(intent: Intent?): ComponentName? {
        val component = intent?.component ?: return null
        if (!isTorrentServerService(component)) return null
        val action = if (intent.action == ACTION_STOP_TORRENT_SERVER) "stop" else "start"
        Protocol.send(
            buildJsonObject {
                put("service", "torrent_server")
                put("action", action)
            }.toString(),
        )
        return component
    }

    @JvmStatic
    fun stopService(intent: Intent?): Boolean {
        val component = intent?.component ?: return false
        if (!isTorrentServerService(component)) return false
        Protocol.send(
            buildJsonObject {
                put("service", "torrent_server")
                put("action", "stop")
            }.toString(),
        )
        return true
    }
}
