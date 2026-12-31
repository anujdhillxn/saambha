# Saambha Android

The phone and Wear OS clients for the Saambha desktop API. The client module
owns the HTTPS requests, the command payload and reply handling. The PC Remote
app on the same device holds its key, finds and pairs with the desktop, and
supplies the SSH tunnel; its library connects the clients to it. These clients
have no mouse controls.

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
The existing application IDs are preserved. Each phone and watch also needs
PC Remote's own app, signed with the same key as these (debug builds from one
machine are). Pair in PC Remote once per device: that covers the ports of all
its apps, Saambha's 8765 included, which each declares as `com.pcremote.PORT`
in its manifest. Leave Saambha turned on there, then test a command. Without
PC Remote, or with Saambha turned off in it, the clients say so.

The clients POST to `https://127.0.0.1:8765/commands` through the tunnel, so
Saambha must listen on its default port. The phone speaks its reply locally;
watch commands request desktop speech.
