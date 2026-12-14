#!/usr/bin/env bash
# Linux keeps its original signed message. Bind native ZIPs to their platform.
set -euo pipefail
umask 077
version=${1:?expected release version}
dist=${2:?expected distribution directory}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
printf '%s\n' "${AETHER_RELEASE_KEY:?missing release signing key}" > "$tmp/key"
unset AETHER_RELEASE_KEY
for platform in linux-x86_64 macos-arm64 windows-x86_64; do
    archive="rune-api-client-$version-$platform.zip"
    prefix="$platform "
    if [[ "$platform" == linux-x86_64 ]]; then
        archive="rune-api-client-$version-$platform.tar.xz"
        prefix=""
    fi
    hash=$(sha256sum "$dist/$archive" | cut -d' ' -f1)
    test "$(cat "$dist/$archive.sha256")" = "$hash  $archive"
    printf '%s%s %s' "$prefix" "$version" "$hash" > "$tmp/message"
    openssl pkeyutl -sign -rawin -inkey "$tmp/key" -in "$tmp/message" -out "$tmp/signature"
    openssl pkeyutl -verify -pubin -rawin -inkey packaging/release.pub -in "$tmp/message" -sigfile "$tmp/signature"
    {
        cat "$tmp/message"
        printf '\n'
        openssl base64 -A -in "$tmp/signature"
        printf '\n'
    } > "$dist/stable-$platform.txt"
done
