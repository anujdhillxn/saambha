# Android and Wear OS device checks

Reuse the loopback TLS and phone/watch command tests in e2e.rs for the
desktop endpoint. They don't check the SSH route, Android TLS validation,
microphone, client UI or device audio.

Run on both a phone and a watch with desktop voice enabled, audible outputs
and a new random phrase for each attempt. Use a disposable paired desktop
where you can inspect SSH forwarding logs and swap the API certificate.

1. **ANDROID-1:** Pair PC Remote and approve the Saambha SSH tunnel only.
   Keep Air Mouse unavailable. Check all app screens and menus, including
   the reply screen below, for the absence of pointer controls.
2. **ANDROID-1, ANDROID-2:** Speak “Repeat [phrase]”. Confirm the SSH forward
   targets desktop 127.0.0.1:8765 and the app sends HTTPS POST /commands
   directly through it to the desktop API, without a relay service. Check
   the phrase in desktop chat and compare the app reply with the desktop
   reply. On phone, expect phone speech and desktop silence. On watch,
   expect desktop speech.
3. **ANDROID-1:** Revoke tunnel approval, disconnect existing sessions and
   try another phrase. Expect no command at the desktop. Restore approval
   and repeat step 2.
4. **ANDROID-1:** Keep SSH approved and the paired CA unchanged. Force a new
   TLS connection for each trial. Present otherwise valid API certificates:
   - Correct hostname, signed by a different CA trusted by the device OS.
   - Signed by the paired desktop CA, but with SANs excluding the TLS host
     (e.g. only DNS:wrong.invalid).

   For each, speak a fresh command. Confirm the SSH forward opens but TLS
   fails before any HTTP request reaches the API. Restore the original
   certificate and repeat step 2 to confirm recovery.

5. **ANDROID-2:** Set the desktop agent timeout to 10 minutes. On each
   device, speak “Wait four minutes, then reply with [phrase]”. Time the
   command at the desktop and confirm the agent stays active for over
   three minutes and finishes before the timeout. If it replies too early,
   repeat with a longer task. Without retrying, check that the app keeps
   waiting past three minutes with no timeout or error and shows the
   eventual desktop reply. Verify speech as in step 2. Restore the previous
   agent timeout after testing both devices.
