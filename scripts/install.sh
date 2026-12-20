#!/usr/bin/env bash
# Sets up what Saambha needs on this machine, only what's missing, so dev-setup.sh runs it every time.
# Installs what the configured harness needs.
set -euo pipefail
cd "$(dirname "$0")/../src/desktop"

step() { printf '\n== %s\n' "$*"; }

step "System packages"
# scripts/packages/*.txt: one apt package a line, with why it's needed after a #.
missing=()
for list in ../../scripts/packages/*.txt; do
    while read -r package why; do
        dpkg-query -W -f='${Status}' "$package" 2>/dev/null | grep -q "ok installed" && continue
        missing+=("$package")
        echo "  $package: ${why#\# }"
    done < <(grep -v '^#' "$list")
done
if [ ${#missing[@]} -gt 0 ]; then
    echo "Installing those with apt, which needs your password (sudo)"
    sudo apt-get install -y "${missing[@]}"
else
    echo "all installed"
fi

step "SQLite (the chat history's database: its STRICT tables need 3.37 or later)"
sqlite=$(dpkg-query -W -f='${Version}' libsqlite3-0)
if dpkg --compare-versions "$sqlite" ge 3.37; then
    echo "$sqlite"
else
    echo "SQLite $sqlite is too old: upgrade libsqlite3-0 to 3.37 or later" >&2
    exit 1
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
# Beside the binary, where a packaged app keeps it, so the app can show the command that runs it.
ln -sfn ../../../../scripts/speech.sh target/release/speech.sh
mkdir -p "$HOME/.local/bin"
ln -sfn "$PWD/target/release/saambha" "$HOME/.local/bin/saambha"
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
# The same ID in the user's folder would hide the packaged entry, so with the .deb installed the dev build goes without.
if [ -e "/usr/share/applications/${entry##*/}" ]; then
    [ ! -e "$entry" ] || { rm "$entry"; changed=1; }
else
    [ "$(cat "$entry" 2>/dev/null)" = "$wanted" ] || { mkdir -p "$(dirname "$entry")"; printf '%s\n' "$wanted" > "$entry"; changed=1; }
fi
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
if [ -f .env ]; then
    settings=$(python3 ../../scripts/migrate-preferences.py --preview)
else
    settings=$(target/release/saambha settings)
fi
eval "$settings"

IFS=: read -ra skills_dirs <<< "$SKILLS_DIR"
for skills_dir in "${skills_dirs[@]}"; do
    step "Skills ($skills_dir)"
    if [ -d "$skills_dir" ]; then
        echo "found"
    else
        mkdir -p "$skills_dir"
        echo "created (empty): put your skills repo here, or set advanced.skills_dir in preferences.json"
    fi
done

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

setup_codex() {
    step "Codex CLI"
    if command -v codex &>/dev/null || [ -x "$CODEX_BIN" ]; then
        echo "found"
    elif command -v npm &>/dev/null; then
        npm install -g @openai/codex
        echo "Log in once: run \`codex login\`"
    else
        echo "Install Node.js (npm), then run this again: Codex installs with npm" >&2
        exit 1
    fi
}

case "$HARNESS" in
    builtin) setup_ollama "$BUILTIN_MODEL" ;;
    agy) setup_agy ;;
    claude) setup_claude ;;
    codex) setup_codex ;;
    *) echo "Unknown harness '$HARNESS' (SAAMBHA_HARNESS): use builtin, agy, claude or codex" >&2; exit 1 ;;
esac

service() {  # service <name> <description> <command>: a user service that runs while you're logged in
    cat > "$HOME/.config/systemd/user/$1.service" <<UNIT
[Unit]
Description=$2
PartOf=graphical-session.target
After=graphical-session.target

[Service]
Environment=MALLOC_ARENA_MAX=2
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
