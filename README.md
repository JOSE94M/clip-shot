# clip-rs y shot-rs

<img src="packaging/icons/clip-rs.svg" width="72" alt="clip-rs"> <img src="packaging/icons/shot-rs.svg" width="72" alt="shot-rs">

Historial del portapapeles y capturas con anotaciones, nativos en Rust para Wayland (COSMIC, KDE, Hyprland, Sway). Sin GPU, WebView ni conexión a Internet.

## Instalar

```bash
./packaging/deb.sh
sudo apt install ./dist/clip-rs_0.2.0_amd64.deb ./dist/shot-rs_0.2.0_amd64.deb
clip-rs autostart on
```

En Arch o CachyOS: `cd packaging && makepkg -si`.

En COSMIC, elige las teclas en cada app: botón «Atajo» de clip-rs y `shot-rs settings`. En otros escritorios, asigna estas órdenes en los ajustes de teclado:

| Orden | Atajo habitual |
|---|---|
| `clip-rs toggle` | Super+V |
| `shot-rs region` | Impr Pant |
| `shot-rs window` | Alt+Impr Pant |

`clip-rs help` y `shot-rs help` muestran el resto. Solo debe haber un gestor de portapapeles en marcha.

## Cómo está hecho

- `crates/ui-kit`: ventana Wayland (`wl_shm`) y egui pintado por software.
- `clip/`: `core` (tipos y configuración), `wayland` (data-control, app activa, pegado), `storage` (SQLite e imágenes por hash), `ipc` (socket), `ui`, `app`.
- `shot/`: `capture` (ext-image-copy-capture → wlr-screencopy → portal), `editor` (escena vectorial), `export`, `config`, `ui`, `app`.

El demonio de clip-rs no tiene interfaz: el proceso que lanza el atajo dibuja la ventana y termina al cerrarla. shot-rs no tiene demonio. Entrega las capturas a clip-rs por `$XDG_RUNTIME_DIR/clip-rs.sock`; si no está, un proceso propio sirve el portapapeles hasta que se copie otra cosa.

## Privacidad

- El historial de `~/.local/share/clip-rs` va cifrado (XChaCha20-Poly1305) y su clave se guarda en el llavero del escritorio (Secret Service: GNOME Keyring, KWallet, KeePassXC). Sin llavero, clip-rs no arranca. Si pierdes el llavero, pierdes el historial.
- El cifrado protege el disco y las copias de seguridad, no de un programa que ya se ejecute con tu usuario y la sesión abierta.
- Las contraseñas (`x-kde-passwordManagerHint` o apps de `password_apps`) se guardan, pero salen tapadas y no se encuentran buscando su contenido. Con `save_passwords = false` no se guardan.
- No se guarda nada de lo copiado desde `excluded_apps`.
- «Ocultar datos» promedia bloques grandes y los baraja. Para algo crítico, usa un rectángulo relleno.

## Limitaciones

- No hay versión X11.
- GNOME no permite gestores de portapapeles externos en Wayland: clip-rs no funciona ahí.
- Elegir el atajo desde la app solo funciona en COSMIC: edita su archivo de atajos y deja una copia en `custom.bak`.
- La selección se limita a un monitor. `shot-rs window` solo funciona en COSMIC.

## Pruebas

```bash
cargo test --workspace
```

`SNAPSHOT_DIR=/ruta cargo test` guarda imágenes de las ventanas. `UI_KIT_TIMING=1 shot-rs region` muestra lo que tarda en aparecer.

## Licencia

MIT
