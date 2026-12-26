#!/bin/sh
set -eu
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
id=io.github.clipshot.Pulso
modo=${1:---local}
case "$modo" in
    --local|--deb|--tar) ;;
    *) echo "Uso de instalar.sh [--local | --deb | --tar]" >&2; exit 2 ;;
esac
cargo build --release --locked
version=$(awk -F '"' '/^version = /{print $2; exit}' Cargo.toml)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
if [ "$modo" = --local ]; then
    bin="$HOME/.local/bin"
    share="${XDG_DATA_HOME:-$HOME/.local/share}"
else
    mkdir -p dist
    bin="$stage/usr/bin"
    share="$stage/usr/share"
fi
install -Dm755 target/release/pulso-rs "$bin/pulso-rs"
install -Dm644 "data/$id.svg" "$share/icons/hicolor/scalable/apps/$id.svg"
for entry in data/*.desktop; do
    dest="$share/applications/${entry##*/}"
    if [ "$modo" = --local ]; then
        # El panel puede tener un PATH distinto al de la terminal.
        cmd=$(printf '%s' "$bin/pulso-rs" | sed 's/[\\&|]/\\&/g')
        sed "s|^Exec=pulso-rs |Exec=\"$cmd\" |" "$entry" > "$stage/entry"
        entry="$stage/entry"
    fi
    install -Dm644 "$entry" "$dest"
done
install -Dm644 data/waybar.jsonc "$share/doc/pulso-rs/waybar.jsonc"
install -Dm644 ../LICENSE "$share/doc/pulso-rs/copyright"
case "$modo" in
    --local)
        echo "Pulso instalado en $bin. Añádelo desde los ajustes del panel de COSMIC."
        ;;
    --deb)
        arch=$(dpkg --print-architecture)
        mkdir "$stage/DEBIAN"
        cat > "$stage/DEBIAN/control" <<CONTROL
Package: pulso-rs
Version: $version
Architecture: $arch
Section: utils
Priority: optional
Depends: libc6 (>= 2.35), libgcc-s1, libxkbcommon0
Maintainer: Clip Shot <clip-shot@localhost>
Description: Monitor de CPU, GPU, RAM y red para Wayland
 Indicador para COSMIC, ventana de historial y salida para Waybar.
CONTROL
        dpkg-deb --root-owner-group --build "$stage" "dist/pulso-rs_${version}_${arch}.deb"
        ;;
    --tar)
        tar -C "$stage" -czf "dist/pulso-rs-${version}-linux-$(uname -m).tar.gz" usr
        ;;
esac
