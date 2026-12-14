#!/usr/bin/env bash
set -euo pipefail
version=${1:?expected release version}
package="rune-api-client-$version-linux-x86_64"
dist=${2:-target/dist}
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
(cd "$dist" && sha256sum -c "$package.tar.xz.sha256")
tar -xJf "$dist/$package.tar.xz" -C "$tmp"
(
    cd "$tmp/$package"
    sha256sum --quiet -c SHA256SUMS
    grep -q '^Packages listed:' THIRD_PARTY_LICENSES.txt
    export RUNE_API_CLIENT_PREFIX="$tmp/clean prefix"
    bin="$RUNE_API_CLIENT_PREFIX/bin"
    ./install.sh
    test ! -e "$bin/.aether-client/automatic"
    ./install.sh --auto-update
    test -f "$bin/.aether-client/automatic"
    cmp rune-api-client "$bin/rune-api-client"
    cmp rune-run "$bin/rune-run"
    test "$("$bin/rune-run" --version)" = "rune-run $version"
    ./uninstall.sh
    test ! -L "$bin/rune-run"
    test ! -L "$bin/rune-api-client"
    test ! -e "$bin/.aether-client"
)
python3 scripts/check-runner.py "$tmp/$package/rune-run"
