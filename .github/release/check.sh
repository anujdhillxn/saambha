#!/bin/bash
set -euo pipefail
cd dist
sha256sum --check SHA256SUMS
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
dpkg-deb -x ./*.deb "$tmp/deb"
tar -xzf ./*.tar.gz -C "$tmp"
for root in "$tmp/deb" "$tmp"/saambha-*; do
    home=$(mktemp -d "$tmp/home.XXXXXX")
    state=$home/.local/share/saambha/desktop
    bin=$root/usr/bin/saambha
    lib=$root/usr/lib/saambha
    [[ $(patchelf --print-rpath "$lib/saambha") == '$ORIGIN' ]]
    [[ -f "$lib/libgtk4-layer-shell.so.0" ]]
    if find "$root" \( -name '*.pem' -o -name preferences.json -o -name '.env*' \) | grep .; then exit 1; fi
    env -i HOME="$home" PATH=/usr/bin:/bin "$bin" settings > "$tmp/settings"
    grep -Fx "WORKSPACE='$state/agent'" "$tmp/settings"
    grep -Fx "CERT_FILE='$state/cert.pem'" "$tmp/settings"
    test -s "$state/agent/system-prompt.md"
    openssl verify -CAfile "$state/ca.pem" "$state/cert.pem"
    sha256sum "$state/ca.pem" > "$tmp/identity"
    echo custom > "$state/agent/system-prompt.md"
    HOME="$home" "$bin" settings >/dev/null
    sha256sum -c "$tmp/identity"
    grep -Fx custom "$state/agent/system-prompt.md"
done
