#!/bin/bash
# Crea los paquetes en dist/. No necesita sudo. Con nombres detrás, solo esos:
# ./packaging/deb.sh files-rs
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
arch=$(dpkg --print-architecture)
apps=("$@")
[ $# -gt 0 ] || apps=(clip-rs shot-rs clock-rs files-rs term-rs)
cargo build --release --locked "${apps[@]/#/--package=}"
mkdir -p dist

package() { # nombre, descripción, recomendados
    [[ " ${apps[*]} " == *" $1 "* ]] || return 0
    local root
    root=$(mktemp -d)
    chmod 755 "$root"
    install -Dm755 "target/release/$1" "$root/usr/bin/$1"
    install -Dm644 "packaging/$1.desktop" "$root/usr/share/applications/$1.desktop"
    install -Dm644 "packaging/icons/$1.svg" "$root/usr/share/icons/hicolor/scalable/apps/$1.svg"
    install -Dm644 LICENSE "$root/usr/share/doc/$1/copyright"
    # clip-rs se crea el suyo con «clip-rs autostart on».
    if [ "$1" = files-rs ]; then
        install -Dm644 -t "$root/usr/lib/systemd/user" packaging/files-rs.service packaging/files-rs-portal.service
        install -Dm644 packaging/files-rs.portal "$root/usr/share/xdg-desktop-portal/portals/files-rs.portal"
        install -Dm644 -t "$root/usr/share/dbus-1/services" packaging/org.freedesktop.impl.portal.desktop.files_rs.service
    fi
    mkdir -p "$root/DEBIAN"
    cat > "$root/DEBIAN/control" <<CONTROL
Package: $1
Version: $version
Architecture: $arch
Maintainer: $1 <root@localhost>
Depends: libc6 (>= 2.39), libgcc-s1, libxkbcommon0
Recommends: $3
Section: utils
Priority: optional
Description: $2
CONTROL
    dpkg-deb --build --root-owner-group "$root" "dist/$1_${version}_${arch}.deb"
    rm -r "$root"
}

package clip-rs "Historial del portapapeles nativo para Wayland" "gnome-keyring | kwalletmanager"
package shot-rs "Capturas de pantalla con anotaciones para Wayland" "xdg-utils"
package clock-rs "Cuentas atrás y alarmas para Wayland" "sound-theme-freedesktop, pipewire-bin | pulseaudio-utils"
package files-rs "Gestor de archivos ligero para Wayland" "7zip, pigz, zstd, poppler-utils, ffmpeg, udisks2, libglib2.0-bin"
package term-rs "Terminal ligera para Wayland" "fontconfig, fonts-dejavu-core, fonts-noto-color-emoji"
