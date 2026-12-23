#!/usr/bin/env bash
# Packs dist/nano as a .deb. Run it on the Linux it was built on.
# Usage: packaging/deb.sh linux-x64 v1.2.3
set -euo pipefail
cd "$(dirname "$0")/.."
file="nano-$1.deb"
version="${2#v}"
root=dist/deb/root
app=$root/usr/lib/nano-tail
rm -rf dist/deb "$file"
mkdir -p "$app" "$root/usr/bin" "$root/DEBIAN" dist/deb/debian
cp -a dist/nano/. "$app/"
ln -s ../lib/nano-tail/nano-tail "$root/usr/bin/nano-tail"
install -Dm644 packaging/io.github.aftonstjarna.NanoTail.desktop "$root/usr/share/applications/io.github.aftonstjarna.NanoTail.desktop"
install -Dm644 packaging/nano.png "$root/usr/share/icons/hicolor/512x512/apps/io.github.aftonstjarna.NanoTail.png"
install -Dm644 LICENSE "$root/usr/share/doc/nano-tail/copyright"
# dpkg-shlibdeps won't run without a source control file
printf 'Source: nano-tail\n\nPackage: nano-tail\nArchitecture: any\n' > dist/deb/debian/control
depends=$(cd dist/deb && dpkg-shlibdeps -O root/usr/lib/nano-tail/nano-tail | sed -n 's/^shlibs:Depends=//p')
[ -n "$depends" ]
# A tilde sorts a prerelease before its release
cat > "$root/DEBIAN/control" <<EOF
Package: nano-tail
Version: ${version//-/\~}
Architecture: $(dpkg --print-architecture)
Maintainer: Aftonstjarna <Aftonstjarna@users.noreply.github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $depends
Recommends: libvulkan1, mesa-vulkan-drivers
Section: graphics
Priority: optional
Homepage: https://github.com/Aftonstjarna/Nano-Tail
Description: Manga reader with Mihon extensions
EOF
chmod -R u=rwX,go=rX "$root"
# Older Debian can't unpack Ubuntu's default compression
dpkg-deb --root-owner-group -Zxz -b "$root" "$file"
ls -lh "$file"
