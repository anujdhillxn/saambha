# Saambha Android

The phone and Wear OS clients for the Saambha desktop API. The client module
owns the command payload and reply handling. PC Remote supplies discovery,
pairing, SSH and the gateway. These clients have no mouse controls.

Use JDK 17, Android SDKs 34 and 35, and the desktop's PC Remote public CA.
Clone pc-remote next to this repository, or supply
`-PpcRemoteDir=/path/to/pc-remote` to Gradle. The Android library is included
from that build; it is not copied or published.

```sh
cd src/android
./gradlew testDebugUnitTest assembleDebug
```

Install the appropriate APK in `{mobile,wear}/build/outputs/apk/debug/`.
The existing application IDs are preserved. Use the split PC Remote gateway
and grant helper. Configure the saambha service to point at the desktop API
on loopback. Pair each device for the saambha grant and test a command;
the clients POST to `/proxy/saambha/commands`. The phone speaks its reply
locally; watch commands request desktop speech.
