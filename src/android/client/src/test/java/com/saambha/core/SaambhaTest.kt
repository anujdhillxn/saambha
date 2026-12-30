package com.saambha.core

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class SaambhaTest {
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
