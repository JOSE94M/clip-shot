#!/bin/bash
# Instala cada paquete a solas en un Ubuntu 24.04 vacío, con Docker: ninguno
# puede necesitar a otro. ./packaging/probar-deb.sh dist/*.deb
set -euo pipefail
for deb in "$@"; do
    echo "== ${deb##*/}"
    docker run --rm -v "$(realpath "$deb"):/uno.deb:ro" ubuntu:24.04 bash -euc '
        apt-get update -qq
        apt-get install -qqy --no-install-recommends /uno.deb >/dev/null 2>&1
        app=$(dpkg-deb -f /uno.deb Package)
        test "$(dpkg-query -W -f "\${Package}\n" | grep -c -- "-rs$")" = 1
        if ldd "/usr/bin/$app" | grep "not found"; then exit 1; fi
        # Arranca, con algo que no necesita escritorio.
        case $app in pulso-rs) "$app" --check ;; *) "$app" --help ;; esac > /tmp/salida
        head -1 /tmp/salida
        apt-get purge -qqy "$app" >/dev/null
        test ! -e "/usr/bin/$app"'
done
