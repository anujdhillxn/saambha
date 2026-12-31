# Saambha Android

The phone and Wear OS clients for the Saambha desktop API. The client module
owns the HTTPS requests, the command payload and reply handling. PC Remote
supplies discovery, pairing and the SSH tunnel. These clients have no mouse
controls.

Use JDK 17 and Android SDKs 34 and 35. Clone pc-remote next to this
repository, or supply `-PpcRemoteDir=/path/to/pc-remote` to Gradle. The
Android library is included from that build; it is not copied or published.

The build puts the desktop's public CA certificate in the apps, which trust
no other. It's `src/desktop/ca.pem`, which `dev-setup.sh` makes; to build on
another machine, copy that file (never `ca-key.pem`) and give its path as
`SAAMBHA_CA_FILE`. Rebuild and reinstall the apps if the desktop's CA changes.

```sh
cd src/android
./gradlew testDebugUnitTest assembleDebug
```

Install the appropriate APK in `{mobile,wear}/build/outputs/apk/debug/`.
The existing application IDs are preserved. Pair each device with PC Remote
and approve its tunnel to the desktop's port 8765, then test a command. The
clients POST to `https://127.0.0.1:8765/commands` through the tunnel, so
Saambha must listen on its default port. The phone speaks its reply locally;
watch commands request desktop speech.
