# Headless server

Running Saambha without a desktop UI (`saambha server`) and building the binary without desktop UI libraries (`--no-default-features`).

- **SRV-1** `saambha server` starts the local HTTPS API server and background services without a display or desktop UI, skips first-run setup even when no preferences, conversation history, or `SAAMBHA_HARNESS` exist, serves every HTTPS API route, and exits with status `0` on `SIGTERM` or `SIGINT`. Setting overrides (`--<setting> <value>`), `--open-conversation <id>`, and `--prompt <text>` are accepted both before and after `server`; `--open-conversation` resumes that conversation before serving and `--prompt` runs once serving begins.
- **SRV-2** `POST /restart` (and `saambha restart [flags...]`) issued to a headless server preserves headless mode across the restart so the restarted process stays headless without requiring a display.
- **SRV-3** Building `src/desktop/` with `--no-default-features` compiles and passes unit tests without desktop UI libraries, producing a binary with no GTK, GLib, or X11 dynamic library links; the default build enables the `ui` feature. In a build without `ui`, both `saambha` and `saambha server` run headless, and every CLI subcommand (`settings`, `listen`, `command`, `status`, `stop`, `reset`, `restart`, `watch`, `agents`, `artifacts`) works.
