package com.saambha.core

import android.content.Context
import com.pcremote.core.PcRemote
import com.pcremote.core.RemoteSession
import org.json.JSONObject

class Saambha private constructor(val remote: RemoteSession) {
    val serverName get() = remote.serverName

    fun ask(text: String, speakOnDesktop: Boolean = true, onStatus: (String) -> Unit = {}): String =
        sendCommand(text, speakOnDesktop) { path, body -> remote.post(path, body, 130_000, onStatus) }

    companion object {
        fun create(context: Context) = Saambha(PcRemote.forService(context, "saambha").session)
    }
}

internal fun sendCommand(text: String, speakOnDesktop: Boolean, post: (String, JSONObject) -> JSONObject): String {
    val body = JSONObject().put("text", text).put("speak", if (speakOnDesktop) "desktop" else "none")
    return post("/commands", body).optString("text").ifEmpty { "(no reply)" }
}
