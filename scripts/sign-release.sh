#!/usr/bin/env bash
# Sign exactly the UTF-8 bytes "<version> <lowercase sha256>" (no newline).
set -euo pipefail
umask 077
version=${1:?expected release version}
dist=${2:?expected distribution directory}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
archive="rune-api-client-$version-linux-x86_64.tar.xz"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
printf '%s\n' "${AETHER_RELEASE_KEY:?missing release signing key}" > "$tmp/key"
unset AETHER_RELEASE_KEY
hash=$(sha256sum "$dist/$archive" | cut -d' ' -f1)
test "$(cat "$dist/$archive.sha256")" = "$hash  $archive"
printf '%s %s' "$version" "$hash" > "$tmp/message"
openssl pkeyutl -sign -rawin -inkey "$tmp/key" -in "$tmp/message" -out "$tmp/signature"
openssl pkeyutl -verify -pubin -rawin -inkey packaging/release.pub -in "$tmp/message" -sigfile "$tmp/signature"
{
    cat "$tmp/message"
    printf '\n'
    base64 -w0 "$tmp/signature"
    printf '\n'
} > "$dist/stable-linux-x86_64.txt"
