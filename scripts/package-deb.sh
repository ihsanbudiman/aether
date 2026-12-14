#!/usr/bin/env bash
# Called inside package-linux.sh's disposable staging directory.
set -euo pipefail
stage=${1:?expected staged Linux archive}
version=${2:?expected version}
deb=${3:?expected absolute output file}
[[ "$(dpkg --print-architecture)" == amd64 && "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
cd "$(dirname "$stage")"
mkdir -p debian pkg/DEBIAN pkg/usr/bin pkg/usr/share/doc/aether-api-client
install -m 0755 "$stage"/{rune-api-client,rune-run} pkg/usr/bin/
cp -R "$stage/share/." pkg/usr/share/
install -m 0644 "$stage"/{NOTICE.txt,THIRD_PARTY_LICENSES.txt} pkg/usr/share/doc/aether-api-client/

# Derive ABI requirements from both executables, not the build host's package versions.
printf 'Source: aether-api-client\n\nPackage: aether-api-client\nArchitecture: amd64\n' > debian/control
deps=$(dpkg-shlibdeps -O pkg/usr/bin/rune-api-client pkg/usr/bin/rune-run)
[[ "$deps" == shlibs:Depends=?* ]]
cat > pkg/DEBIAN/control <<EOF
Package: aether-api-client
Version: $version
Architecture: amd64
Section: devel
Priority: optional
Maintainer: Aether API Client <ihsanbudiman@users.noreply.github.com>
Homepage: https://github.com/ihsanbudiman/aether
Depends: ca-certificates, libxkbcommon0, ${deps#*=}
Recommends: xdg-utils, libsecret-tools, zenity
Description: Native API client and command-line collection runner
EOF
dpkg-deb --root-owner-group --build pkg "$deb"
test "$(dpkg-deb -f "$deb" Version)" = "$version"
test "$(dpkg-deb -f "$deb" Architecture)" = amd64
dpkg-deb -x "$deb" unpacked
diff -r pkg/usr unpacked/usr
test -x unpacked/usr/bin/rune-api-client
test "$(unpacked/usr/bin/rune-run --version)" = "rune-run $version"
desktop-file-validate unpacked/usr/share/applications/rune-api-client.desktop
(cd "$(dirname "$deb")" && sha256sum "$(basename "$deb")") > "$deb.sha256"
