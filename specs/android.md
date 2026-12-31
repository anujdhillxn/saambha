# Android and Wear OS

- **ANDROID-1** The phone and watch apps send spoken commands to the paired Saambha desktop through the PC Remote app on the same device, over its approved SSH tunnel directly to the desktop HTTPS API (127.0.0.1:8765), trusting only the desktop CA and verifying the TLS hostname. Without the PC Remote app installed, or with Saambha turned off in it, they say so. They work without Air Mouse and expose no pointer controls.
- **ANDROID-2** Both apps wait for the command reply for as long as the desktop works on it, and show it. Phone commands request no desktop speech and the phone reads the reply aloud. Watch commands request speech on the desktop.
