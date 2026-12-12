#!/usr/bin/env bash
# Sets up what Saambha needs on this machine, only what's missing, so start.sh runs it every time.
# Installs what the configured harness needs (SAAMBHA_HARNESS in .env, see src/settings.rs).
set -euo pipefail
cd "$(dirname "$0")/../src/desktop"

step() { printf '\n== %s\n' "$*"; }

step "System packages"
packages=()
reasons=()
need() {  # need <why> <apt package>...
    packages+=("${@:2}")
    reasons+=("  ${*:2}: $1")
}
command -v sox &>/dev/null || need "records the hotkey's voice commands" sox
command -v aplay &>/dev/null || need "plays the spoken replies" alsa-utils
command -v curl &>/dev/null || need "downloads speech, its models and the harness" curl
command -v openssl &>/dev/null || need "makes the HTTPS certificates" openssl
command -v cc &>/dev/null || need "building the app and speech recognition" build-essential
command -v cmake &>/dev/null || need "building speech recognition (whisper.cpp)" cmake
pkg-config --exists gtk4 2>/dev/null || need "building the app (GTK 4)" libgtk-4-dev
command -v meson &>/dev/null || need "building gtk4-layer-shell, which the dot floats above the other windows with" meson
command -v ninja &>/dev/null || need "building gtk4-layer-shell" ninja-build
command -v bwrap &>/dev/null || need "the sandbox the agents Saambha hands tasks to work in" bubblewrap
command -v Xvfb &>/dev/null || need "the display of its own saambha-test runs the app on" xvfb

if [ ${#packages[@]} -gt 0 ]; then
    echo "Installing with apt, which needs your password (sudo):"
    printf '%s\n' "${reasons[@]}"
    sudo apt-get install -y "${packages[@]}"
else
    echo "all installed"
fi

step ".env"
if [ -f .env ]; then
    echo "exists"
else
    cp .env.sample .env
    echo "created from .env.sample: add your secrets and settings"
fi

step "Git hooks (the quick checks before each commit)"
if [ "$(git -C .. config core.hooksPath)" = .githooks ]; then
    echo "set"
else
    git -C .. config core.hooksPath .githooks
    echo "set up"
fi

step "HTTPS certificates"
../../scripts/gen_certs.sh .
echo "ok"

step "Mouse (the apps' touchpad moves a virtual one)"
if [ -w /dev/uinput ]; then
    echo "ok"
else
    echo "Making virtual input devices (/dev/uinput) takes a udev rule that allows it for whoever is logged in,"
    echo "which needs your password (sudo)"
    echo 'KERNEL=="uinput", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/70-saambha-uinput.rules >/dev/null
    sudo udevadm control --reload
    sudo udevadm trigger --name-match=uinput
    echo "allowed"
fi

step "The app (the server, the dot and its chat panel)"
if ! command -v cargo &>/dev/null && [ ! -x "$HOME/.cargo/bin/cargo" ]; then
    echo "Installing Rust (rustup, into ~/.cargo) to build it"
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --component clippy --no-modify-path
fi
../../scripts/gtk4-layer-shell.sh
PATH="$HOME/.cargo/bin:$PATH" cargo build --release
echo "ok"

step "App icon and desktop entry (the chat's window, in Alt+Tab and the dock)"
icons="$HOME/.local/share/icons/hicolor"
changed=
for size in 16 24 32 48 64 128 512; do
    to="$icons/${size}x${size}/apps/dev.saambha.desktop.png"
    cmp -s "icons/icon-$size.png" "$to" || { mkdir -p "$(dirname "$to")"; cp "icons/icon-$size.png" "$to"; changed=1; }
done
entry="$HOME/.local/share/applications/dev.saambha.desktop.desktop"
wanted="[Desktop Entry]
Type=Application
Name=Saambha
Comment=Voice assistant
Exec=$PWD/target/release/saambha
Icon=dev.saambha.desktop
StartupWMClass=saambha
NoDisplay=true"
[ "$(cat "$entry" 2>/dev/null)" = "$wanted" ] || { mkdir -p "$(dirname "$entry")"; printf '%s\n' "$wanted" > "$entry"; changed=1; }
if [ -n "$changed" ]; then
    command -v gtk-update-icon-cache &>/dev/null && gtk-update-icon-cache -q -t "$icons" || true
    echo "installed"
else
    echo "ok"
fi

step "Speech (whisper.cpp, piper and their models)"
../../scripts/speech.sh
echo "ok"

# The settings the rest depends on, as the app sees them.
eval "$(target/release/saambha settings)"

step "Skills ($SKILLS_DIR)"
if [ -d "$SKILLS_DIR" ]; then
    echo "found"
else
    mkdir -p "$SKILLS_DIR"
    echo "created (empty): put your skills repo here, or set SAAMBHA_SKILLS_DIR in .env"
fi

setup_agy() {
    step "Antigravity CLI (agy)"
    if command -v agy &>/dev/null || [ -x "$HOME/.local/bin/agy" ]; then
        echo "found"
    else
        curl -fsSL https://antigravity.google/cli/install.sh | bash
        echo "Sign in once: run \`agy\`"
    fi
}

setup_ollama() {  # $1: the model, e.g. saambha-gemma4:e4b
    local model=$1 base=${1#saambha-}
    step "Ollama ($model)"
    if ! command -v ollama &>/dev/null; then
        echo "Installing Ollama with its official script, which needs your password (sudo) to install it system-wide"
        curl -fsSL https://ollama.com/install.sh | sh
    fi
    ollama show "$base" &>/dev/null || ollama pull "$base"
    if [ "$model" != "$base" ] && ! ollama show "$model" --parameters 2>/dev/null | grep -qE "^num_ctx +$OLLAMA_CONTEXT\$"; then
        local modelfile
        modelfile=$(mktemp)
        printf 'FROM %s\nPARAMETER num_ctx %s\n' "$base" "$OLLAMA_CONTEXT" > "$modelfile"
        ollama create "$model" -f "$modelfile"
        rm "$modelfile"
    fi
    echo "ok"
}

setup_claude() {
    step "Claude Code"
    if command -v claude &>/dev/null; then
        echo "found $(claude --version)"
    else
        curl -fsSL https://claude.ai/install.sh | bash
        echo "Log in once: run \`claude\`, then /login"
    fi
}

case "$HARNESS" in
    builtin) setup_ollama "$BUILTIN_MODEL" ;;
    agy) setup_agy ;;
    claude) setup_claude ;;
    *) echo "Unknown harness '$HARNESS' (SAAMBHA_HARNESS): use builtin, agy or claude" >&2; exit 1 ;;
esac

service() {  # service <name> <description> <command>: a user service that runs while you're logged in
    cat > "$HOME/.config/systemd/user/$1.service" <<UNIT
[Unit]
Description=$2
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=$3
Restart=on-failure

[Install]
WantedBy=graphical-session.target
UNIT
}

step "Background service"
mkdir -p "$HOME/.config/systemd/user"
service saambha "Saambha voice assistant" "$PWD/target/release/saambha"
systemctl --user daemon-reload
systemctl --user enable --quiet saambha
echo "ok"
