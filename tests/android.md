# Android and Wear OS device checks

The phone/watch case in e2e.rs starts at the desktop HTTPS endpoint. It
doesn't exercise PC Remote, microphone input, client UI or device audio.

Run on both a phone and a watch with the desktop voice enabled. Use a quiet
desktop, audible outputs and a new random phrase for each attempt.

1. **ANDROID-1:** Pair PC Remote with the desktop. Enable only the Saambha
   grant, leaving Air Mouse unavailable. Inspect the app's screens and menus,
   including the reply screen below: expect no pointer controls.
2. **ANDROID-1, ANDROID-2:** Speak “Repeat [phrase]” into the app. Check the
   paired desktop chat for that command. Compare the reply shown in the app
   with the desktop reply. On phone, listen for the reply on the phone and
   silence on the desktop. On watch, listen for the reply on the desktop.
3. **ANDROID-1:** Revoke the Saambha grant and try a fresh phrase. Expect
   no new command at the desktop. Restore the grant and repeat step 2.
