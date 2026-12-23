#!/bin/bash
# Run from the repository root, with the tested release executable and gtk4-layer-shell.
set -euo pipefail
version=$(sed -n 's/^version = "\(.*\)"/\1/p' src/desktop/Cargo.toml)
version=${version%.0}
if [[ ${GITHUB_REF_TYPE:-} == tag && $GITHUB_REF_NAME != "v$version" ]]; then
    echo "Expected tag v$version" >&2
    exit 1
fi
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
root=$out/saambha-$version
lib=$root/usr/lib/saambha
install -Dm755 .github/release/saambha "$root/usr/bin/saambha"
install -Dm755 "$1" "$lib/saambha"
patchelf --set-rpath '$ORIGIN' "$lib/saambha"
install -m644 "$2" "$lib/libgtk4-layer-shell.so.0"
install -m644 .github/release/gtk4-layer-shell.LICENSE scripts/gen_certs.sh scripts/speech.sh "$lib/"
for path in system-prompt.md .agy/hooks.json .claude/settings.json; do
    install -Dm644 "agent/$path" "$lib/agent/$path"
done
# Installed copies do not have a developer checkout.
sed -i -e '/^- If something is fundamentally broken/d' \
    -e 's|$app/target/release/saambha|saambha|g;s|$app/ca.pem|~/.local/share/saambha/desktop/ca.pem|g' "$lib/agent/system-prompt.md"
install -Dm644 CHANGELOG.md "$root/usr/share/doc/saambha/CHANGELOG.md"
mkdir -p dist
tar -C "$out" --owner=0 --group=0 -czf "dist/saambha-$version-linux-x86_64.tar.gz" "saambha-$version"
mkdir -p "$root/DEBIAN" "$root/usr/lib/systemd/user" "$root/usr/share/applications"
cat > "$root/DEBIAN/control" <<CONTROL
Package: saambha
Version: $version
Architecture: amd64
Maintainer: Anuj Dhillon <anujdhillxn@users.noreply.github.com>
Depends: libc6 (>= 2.39), libgtk-4-1 (>= 4.14), libsqlite3-0 (>= 3.37), libgcc-s1, openssl, curl, ca-certificates, jq, util-linux, bubblewrap, git, sox, alsa-utils
Description: Highly optimized agentic harness for the Linux desktop
CONTROL
cat > "$root/usr/lib/systemd/user/saambha.service" <<'UNIT'
[Unit]
Description=Saambha agentic harness
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=/usr/bin/saambha
Restart=on-failure

[Install]
WantedBy=graphical-session.target
UNIT
cat > "$root/usr/share/applications/dev.saambha.desktop.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Saambha
Comment=Agentic harness for the desktop
Exec=/usr/bin/saambha
Icon=dev.saambha.desktop
StartupWMClass=saambha
Categories=Utility;
Terminal=false
DESKTOP
for size in 16 24 32 48 64 128 512; do
    install -Dm644 "src/desktop/icons/icon-$size.png" "$root/usr/share/icons/hicolor/${size}x${size}/apps/dev.saambha.desktop.png"
done
dpkg-deb --root-owner-group --build "$root" dist/
(cd dist && sha256sum *.deb *.tar.gz > SHA256SUMS)
awk -v version="$version" '/^## / { if (show) exit; show=($2 == version); next } show && NF {print $0 "\n"}' CHANGELOG.md > dist/notes.md
test -s dist/notes.md
