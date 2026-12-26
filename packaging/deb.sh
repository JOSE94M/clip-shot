#!/bin/bash
# Crea los paquetes de clip-rs, shot-rs y clock-rs en dist/. No necesita sudo.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
arch=$(dpkg --print-architecture)
cargo build --release --locked
mkdir -p dist

package() { # nombre, descripción, recomendados
    local root
    root=$(mktemp -d)
    chmod 755 "$root"
    install -Dm755 "target/release/$1" "$root/usr/bin/$1"
    install -Dm644 "packaging/$1.desktop" "$root/usr/share/applications/$1.desktop"
    install -Dm644 "packaging/icons/$1.svg" "$root/usr/share/icons/hicolor/scalable/apps/$1.svg"
    install -Dm644 LICENSE "$root/usr/share/doc/$1/copyright"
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

package clip-rs "Historial del portapapeles nativo para Wayland" "gnome-keyring | kwalletmanager, shot-rs"
package shot-rs "Capturas de pantalla con anotaciones para Wayland" "clip-rs, xdg-utils"
package clock-rs "Cuentas atrás y alarmas para Wayland" "sound-theme-freedesktop, pipewire-bin | pulseaudio-utils"
