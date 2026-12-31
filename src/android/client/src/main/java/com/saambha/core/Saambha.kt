package com.saambha.core

import android.content.Context
import com.pcremote.core.PcRemote
import com.pcremote.core.RemoteSession
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONObject
import java.io.IOException
import java.net.Proxy
import java.security.KeyStore
import java.security.cert.CertificateFactory
import java.util.concurrent.TimeUnit
import javax.net.SocketFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.TrustManagerFactory
import javax.net.ssl.X509TrustManager

private const val PORT = 8765

class Saambha private constructor(val remote: RemoteSession, private val trust: X509TrustManager) {
    val serverName get() = remote.serverName

    fun ask(text: String, speakOnDesktop: Boolean = true, onStatus: (String) -> Unit = {}): String =
        remote.withTunnel(onStatus) { sockets ->
            val client = tunnelClient(sockets, trust)
            try {
                sendCommand(text, speakOnDesktop) { path, body -> client.post(path, body) }
            } finally {
                client.connectionPool.evictAll()
            }
        }

    companion object {
        fun create(context: Context): Saambha {
            val trust = context.resources.openRawResource(R.raw.saambha_ca).use { trusting(it.readBytes()) }
            return Saambha(PcRemote.forPort(context, PORT).session, trust)
        }
    }
}

/** Trusts only what the CA certificate [ca] signed, not the system's CAs. */
internal fun trusting(ca: ByteArray): X509TrustManager {
    val store = KeyStore.getInstance(KeyStore.getDefaultType()).apply {
        load(null, null)
        setCertificateEntry("desktop", CertificateFactory.getInstance("X.509").generateCertificate(ca.inputStream()))
    }
    val factory = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm()).apply { init(store) }
    return factory.trustManagers.single() as X509TrustManager
}

internal fun tunnelClient(sockets: SocketFactory, trust: X509TrustManager): OkHttpClient {
    val tls = SSLContext.getInstance("TLS").apply { init(null, arrayOf(trust), null) }
    return OkHttpClient.Builder()
        .socketFactory(sockets)
        .sslSocketFactory(tls.socketFactory, trust)
        .proxy(Proxy.NO_PROXY)
        .followRedirects(false)
        .followSslRedirects(false)
        .retryOnConnectionFailure(false) // a command sent twice could run twice
        .readTimeout(0, TimeUnit.SECONDS) // none: a command can take days, and hanging up cancels it
        .build()
}

internal fun OkHttpClient.post(path: String, body: JSONObject): JSONObject {
    val request = Request.Builder()
        .url("https://127.0.0.1:$PORT$path")
        .post(body.toString().toRequestBody("application/json".toMediaType()))
        .build()
    return newCall(request).execute().use { response ->
        if (!response.isSuccessful) throw IOException("Desktop returned HTTP ${response.code}")
        JSONObject(response.body!!.string())
    }
}

internal fun sendCommand(text: String, speakOnDesktop: Boolean, post: (String, JSONObject) -> JSONObject): String {
    val body = JSONObject().put("text", text).put("speak", if (speakOnDesktop) "desktop" else "none")
    return post("/commands", body).optString("text").ifEmpty { "(no reply)" }
}
