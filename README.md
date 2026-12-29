# clip-rs, shot-rs, clock-rs, files-rs y term-rs

<img src="packaging/icons/clip-rs.svg" width="72" alt="clip-rs"> <img src="packaging/icons/shot-rs.svg" width="72" alt="shot-rs"> <img src="packaging/icons/clock-rs.svg" width="72" alt="clock-rs"> <img src="packaging/icons/files-rs.svg" width="72" alt="files-rs"> <img src="packaging/icons/term-rs.svg" width="72" alt="term-rs">

Historial del portapapeles, capturas con anotaciones, reloj con cuentas atrás y alarmas, gestor de archivos y terminal, nativos en Rust para Wayland (COSMIC, KDE, Hyprland, Sway). Sin GPU, WebView ni conexión a Internet.

## Instalar

Son independientes: instala solo las que quieras. En Ubuntu 24.04, Pop!_OS 24.04 o posteriores, descarga su `.deb` de la [última versión](https://github.com/JOSE94M/clip-shot/releases/latest) y, en la carpeta de la descarga:

```bash
sudo apt install ./clip-rs_*_amd64.deb
```

Para que clip-rs arranque con la sesión: `clip-rs autostart on`.

Para compilarlas, con [Rust](https://rustup.rs) instalado, `./packaging/deb.sh` deja los paquetes en `dist/`; con un nombre detrás, solo ese: `./packaging/deb.sh files-rs`. El monitor de recursos para la barra, [Pulso](pulso/README.md), se compila aparte: `./pulso/instalar.sh --deb` lo deja en `pulso/dist/`.

En Arch o CachyOS: `cd packaging && makepkg -si`.

Si actualizas desde la 0.5 y ya usas el servicio de clip-rs, ejecuta una vez `systemctl --user restart clip-rs` para cargar el binario nuevo.

## Ajustes

Usa el engranaje de la parte inferior del historial, de la barra de captura o de la esquina superior derecha del reloj. En shot-rs también puedes ejecutar `shot-rs settings`.

- **clip-rs** permite elegir si Intro pega o solo copia, la posición de apertura y los límites por entrada, cantidad y espacio. En Privacidad se configuran las contraseñas, las exclusiones y los terminales con un identificador por línea. El demonio aplica los cambios al recibir la siguiente copia, sin reiniciar. La posición cambia al volver a abrir la ventana.
- **shot-rs** permite elegir carpeta, plantilla y formato con un ejemplo del nombre disponible. La lupa se actualiza al volver a la selección. Los cambios de puntero y de estilo inicial de dibujo se aplican a la siguiente captura. También se puede activar la copia al guardar y el aviso.
- **clock-rs** permite silenciar los avisos, elegir y probar tres sonidos del sistema, cambiar la duración de 1 a 3600 segundos y posponer entre 1 y 1440 minutos. Los cambios se aplican al abrir el siguiente aviso.

En **Apariencia**, elige Ciruela (de fábrica), Cobre, Cereza, Grafito o Noche. Pulsa una muestra o escribe `#RRGGBB` para personalizar fondo, tarjetas, texto y acento. El panel calcula los tonos secundarios y mantiene la última vista previa válida si el contraste del texto baja de 4,5 a 1. «Guardar» conserva los cambios. «Cerrar» o Esc descartan los cambios pendientes. «Usar estos colores en las otras apps» copia inmediatamente solo la paleta. Las demás aplicaciones la leen al abrirse. Los colores de anotación son independientes.

Cada app guarda sus colores en `~/.config/<app>/theme.toml`, junto a `config.toml`. Se respeta `XDG_CONFIG_HOME`. La 0.6 mantiene los campos anteriores de clip-rs y shot-rs. Si vuelves a la 0.5, las versiones antiguas ignoran el tema y los ajustes nuevos del reloj. No hay que quitar campos de los archivos existentes.

## Atajos

En COSMIC, abre el engranaje y entra en «Atajo» en clip-rs. En shot-rs, selecciona una zona y pulsa el engranaje de la barra o ejecuta `shot-rs settings`. Puedes volver a la captura con «Cerrar» sin perder las anotaciones.

1. En shot-rs, elige «Zona», «Ventana» o «Pantalla completa». Cada modo tiene su propio atajo.
2. Pulsa «Detectar» y teclea la combinación. Esc cancela la detección. Para letras, signos, espacio y teclas muertas añade Super, Ctrl o Alt. Mayús por sí sola no basta.
3. Pulsa «Guardar». En shot-rs puedes cambiar de modo y guardar los tres atajos a la vez. Si algún atajo está ocupado, revisa qué acción se sustituiría y confirma con «Sustituir».

Durante la detección se pide al compositor que deje pasar sus atajos. Si intercepta la combinación, cancela y usa las casillas y la lista manual. Las teclas se identifican según la distribución activa, incluida la Ñ.

En otros escritorios, asigna estas órdenes en los ajustes de teclado.

| Orden | Atajo habitual |
|---|---|
| `clip-rs toggle` | Super+V |
| `shot-rs region` | Impr Pant |
| `shot-rs window` | Alt+Impr Pant |
| `shot-rs full` | Mayús+Impr Pant |

`clip-rs help` y `shot-rs help` muestran el resto. Solo debe haber un gestor de portapapeles en marcha.

## Reloj

`clock-rs` abre la ventana y `clock-rs timer 10m Pizza` empieza una cuenta atrás desde la terminal. Los tiempos se escriben como `10` (minutos), `45s` o `1h 30m`. `clock-rs list` muestra lo programado.

Los avisos suenan aunque la ventana esté cerrada: los lanza systemd con `clock-rs.timer`, que se crea en `~/.config/systemd/user` y se borra cuando no queda nada pendiente. De fábrica suenan durante un máximo de cinco minutos. clock-rs no despierta un equipo suspendido o apagado: avisa al volver y, si ya ha pasado el tiempo de sonido configurado, sin sonido.

## Archivos

`files-rs` abre la carpeta personal y `files-rs RUTA…` lo que se le diga, una pestaña por carpeta. Instalarlo no cambia quién abre las carpetas: eso se elige en Ajustes → Sistema o con `files-rs default on`, que también atiende «Mostrar en la carpeta» de otros programas desde la siguiente sesión. `files-rs default off` lo deja como estaba. Si se desinstala, las abre otra vez el de antes.

También puede ser la ventana de «Abrir», «Subir» y «Guardar como» de las demás aplicaciones: se enciende en Ajustes → Sistema, o con `files-rs chooser on`, y `files-rs chooser off` vuelve a la del escritorio. Hace falta el paquete, porque el escritorio solo conoce las que instala uno. Vale para lo que la pide al sistema (navegadores, Flatpak y muchas otras); los programas que traen su propia ventana siguen con ella.

Comprimir y extraer, las miniaturas de PDF y vídeo, los USB y las carpetas de red usan programas del sistema (7zip, poppler, ffmpeg, udisks2, GVfs). Si falta uno, lo demás funciona igual. No comprime ni extrae con contraseña.

Ctrl y la rueda, o Ctrl y `+` o `-`, cambian el tamaño de los archivos entre el 80 y el 300 %, y Ctrl+0 vuelve al normal. Se recuerda para la próxima vez y también está en Ajustes → Vista.

«Abrir en una terminal» (F4) está en el menú de las carpetas y en el de lo vacío. Usa term-rs si está instalada y, si no, la terminal del sistema.

Para crear una carpeta no hace falta un hueco: está el botón junto al número de elementos, el botón derecho sobre cualquier archivo o Ctrl+Mayús+N.

El ojo de la barra o Ctrl+H enseñan y esconden los archivos ocultos, también al buscar. Se recuerda para la próxima vez.

## Terminal

`term-rs` abre tu shell; `term-rs -w carpeta` empieza en esa carpeta y `term-rs -e orden` ejecuta una orden. Las terminales abiertas salen a la izquierda, con lo que tienen en marcha y cuánto llevan.

| Atajo | |
|---|---|
| Ctrl+Mayús+T, Ctrl+Mayús+W | Abrir otra en la misma carpeta, cerrar |
| Ctrl+Tab | La siguiente; con Mayús, la anterior |
| Ctrl+Mayús+D, Ctrl+Mayús+E | Partir la pantalla a la derecha o abajo; la raya se arrastra |
| Ctrl+Mayús y flechas | Pasar a la que está al lado |
| Ctrl+Mayús+S | Guardar la terminal, con su nombre y su carpeta, o dejar de guardarla |
| Ctrl+Mayús+L | Mostrar u ocultar la lista |
| Ctrl+Mayús+R | Ponerle nombre; también con doble clic en la lista |
| Ctrl+Mayús+H | Historial a la derecha: busca, y al pinchar una orden la pega sin ejecutarla |
| Ctrl+Mayús+F | Buscar en lo que ha salido |
| Ctrl+Mayús+C, Ctrl+Mayús+V | Copiar y pegar; el botón derecho y Ctrl+V también pegan |
| Ctrl y `+`, `-` o la rueda | Tamaño de la letra |

Pregunta antes de cerrar algo en marcha y antes de pegar varias líneas que se ejecutarían solas. Ctrl+V se puede dejar para los programas en Ajustes → Uso. Los emojis salen en color si está Noto Color Emoji (o la que use el sistema, si trae imágenes PNG).

En la lista, una raya une las que se ven juntas y el botón derecho abre un menú con todo lo anterior. Las guardadas que no están abiertas salen debajo: con un clic se abren en su carpeta. Se guardan en `~/.config/term-rs/guardadas.toml`.

Con bash, cada orden lleva una señal al margen (en marcha, bien o con error) y, a la derecha, el código de error y lo que ha tardado si pasa de un segundo. Al pasar el ratón por su línea salen el tiempo exacto y dos botones: copiarla y ponerla otra vez en la línea, sin ejecutarla. No toca `~/.bashrc`; dentro de `ssh` o de otro shell no hay señales.

El historial es el de bash (`~/.bash_history`), sin repetir y aunque haya erratas en lo que se busca. Cada orden se apunta al acabar, no al cerrar la terminal. Con la configuración de Ubuntu, las que empiezan por un espacio no se guardan.

## Cómo está hecho

- `crates/ui-kit`: ventana Wayland (`wl_shm`) y egui pintado por software.
- `clip/`: `core` (tipos y configuración), `wayland` (data-control, app activa, pegado), `storage` (SQLite e imágenes por hash), `ipc` (socket), `ui`, `app`.
- `shot/`: `capture` (ext-image-copy-capture → wlr-screencopy → portal), `editor` (escena vectorial), `export`, `config`, `ui`, `app`.
- `files/`: `app` (ventana), `index` (buscador de todo el disco), `ops` (copiar, mover, papelera y deshacer).
- `term/`: `session` (el programa y su pantalla, con el motor de Alacritty), `history` (órdenes de antes), `grid` (pintar el texto), `window`.
- `pulso/`: CPU, GPU, RAM y red en el panel de COSMIC, en una ventana o en Waybar. Es un proyecto aparte que usa `ui-kit`.
- `clock/`: `alerts` (tiempos y archivo), `schedule` (systemd), `window`, `ring` (aviso y sonido).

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
- Elegir el atajo desde la app solo funciona en COSMIC: edita `~/.config/cosmic/com.system76.CosmicSettings.Shortcuts/v1/custom` y guarda la versión anterior en `com.system76.CosmicSettings.Shortcuts/custom.bak`, fuera de `v1`.
- clock-rs necesita systemd, y files-rs solo para «Mostrar en la carpeta» y para elegir los archivos de otras aplicaciones.
- La selección se limita a un monitor. `shot-rs window` solo funciona en COSMIC.

## Pruebas

```bash
mkdir -p dist/capturas
XDG_CONFIG_HOME="$(mktemp -d)" SNAPSHOT_DIR="$PWD/dist/capturas" cargo test --workspace
```

`SNAPSHOT_DIR=/ruta cargo test` guarda imágenes de las ventanas. Los archivos con `tema-0` muestran Ciruela y los de `tema-1` muestran Cobre. `UI_KIT_TIMING=1 shot-rs region` muestra lo que tarda en aparecer.

## Licencia

MIT
