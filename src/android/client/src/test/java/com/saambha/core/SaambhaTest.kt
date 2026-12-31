package com.saambha.core

import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.SocketPolicy
import okhttp3.tls.HandshakeCertificates
import okhttp3.tls.HeldCertificate
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Rule
import org.junit.Test
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketAddress
import javax.net.SocketFactory
import javax.net.ssl.SSLException

class SaambhaTest {
    @get:Rule val desktop = MockWebServer()
    private val ca = HeldCertificate.Builder().certificateAuthority(0).build()

    /** Stands in for the SSH tunnel: whatever is dialled, it reaches [desktop], and keeps what was asked for. */
    private inner class Tunnel : SocketFactory() {
        val dialled = mutableListOf<SocketAddress>()

        override fun createSocket() = object : Socket() {
            override fun connect(endpoint: SocketAddress, timeout: Int) {
                dialled += endpoint
                super.connect(InetSocketAddress(InetAddress.getLoopbackAddress(), desktop.port), timeout)
            }
        }

        override fun createSocket(host: String, port: Int) = throw UnsupportedOperationException()
        override fun createSocket(host: String, port: Int, local: InetAddress, localPort: Int) = throw UnsupportedOperationException()
        override fun createSocket(host: InetAddress, port: Int) = throw UnsupportedOperationException()
        override fun createSocket(host: InetAddress, port: Int, local: InetAddress, localPort: Int) = throw UnsupportedOperationException()
    }

    private fun serveAs(name: String, signer: HeldCertificate = ca) {
        val certificate = HeldCertificate.Builder().addSubjectAlternativeName(name).signedBy(signer).build()
        desktop.useHttps(HandshakeCertificates.Builder().heldCertificate(certificate).build().sslSocketFactory(), false)
    }

    private fun post(tunnel: Tunnel = Tunnel()) =
        tunnelClient(tunnel, trusting(ca.certificate.encoded)).post("/commands", JSONObject().put("text", "hello"))

    // ANDROID-1
    @Test fun postsToTheDesktopsHttpsApiThroughTheTunnel() {
        serveAs("127.0.0.1")
        desktop.enqueue(MockResponse().setBody("""{"text": "hello back"}"""))
        val tunnel = Tunnel()

        assertEquals("hello back", post(tunnel).getString("text"))

        val request = desktop.takeRequest()
        assertEquals("POST", request.method)
        assertEquals("/commands", request.path)
        assertEquals("hello", JSONObject(request.body.readUtf8()).getString("text"))
        assertEquals(listOf(InetSocketAddress("127.0.0.1", 8765)), tunnel.dialled)
    }

    // ANDROID-1
    @Test fun refusesACertificateFromAnotherCa() {
        serveAs("127.0.0.1", HeldCertificate.Builder().certificateAuthority(0).build())
        assertThrows(SSLException::class.java) { post() }
        assertEquals(0, desktop.requestCount)
    }

    // ANDROID-1
    @Test fun refusesACertificateForAnotherHost() {
        serveAs("example.com")
        assertThrows(SSLException::class.java) { post() }
        assertEquals(0, desktop.requestCount)
    }

    // ANDROID-2
    @Test fun waitsForTheReplyWithoutALimit() {
        val client = tunnelClient(Tunnel(), trusting(ca.certificate.encoded))
        assertEquals(0, client.readTimeoutMillis)
        assertEquals(0, client.callTimeoutMillis)
    }

    @Test fun failuresAndRedirectsAreErrors() {
        serveAs("127.0.0.1")
        for (status in listOf(500, 307)) {
            desktop.enqueue(MockResponse().setResponseCode(status).setHeader("Location", "/elsewhere"))
            assertEquals("Desktop returned HTTP $status", assertThrows(IOException::class.java) { post() }.message)
        }
        assertEquals(2, desktop.requestCount)
    }

    @Test fun aCommandWhoseConnectionDropsIsNotSentAgain() {
        serveAs("127.0.0.1")
        desktop.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
        desktop.enqueue(MockResponse().setBody("{}"))
        assertThrows(IOException::class.java) { post() }
        assertEquals(1, desktop.requestCount)
    }

    @Test fun phonePostsCommandsAndSpeaksLocally() {
        val result = sendCommand("hello", false) { path, body ->
            assertEquals("/commands", path)
            assertEquals("none", body.getString("speak"))
            assertEquals("hello", body.getString("text"))
            JSONObject().put("text", "hello back")
        }
        assertEquals("hello back", result)
    }

    @Test fun watchRequestsDesktopSpeech() {
        val result = sendCommand("hello", true) { _, body ->
            assertEquals("desktop", body.getString("speak"))
            JSONObject()
        }
        assertEquals("(no reply)", result)
    }
}
