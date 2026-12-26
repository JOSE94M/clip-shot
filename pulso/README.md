# Pulso

Monitor en Rust para Linux. Incluye un indicador de panel para COSMIC, una ventana Wayland independiente y salidas de texto para otras barras. Se compila como proyecto separado dentro del repositorio porque reutiliza el dibujado por software de `../crates/ui-kit`.

## Instalación

Desde esta carpeta, con Rust estable reciente y las herramientas de compilación del sistema, ejecuta `./instalar.sh`. El instalador local escribe en `~/.local/bin` y en el directorio de datos del usuario. No necesita permisos de administrador ni cambia la configuración del panel.

En COSMIC, abre los ajustes del panel superior, entra en la lista de applets y añade **Pulso**. El clic izquierdo muestra el historial y el derecho abre los ajustes. Pulsa **En vivo** para pausar las lecturas. El indicador está diseñado para paneles horizontales.

La entrada **Pulso** del menú de aplicaciones abre la ventana independiente. También puedes iniciar `~/.local/bin/pulso-rs --window`. La interfaz gráfica requiere una sesión Wayland. La lectura por terminal funciona sin sesión gráfica.

Para crear paquetes, ejecuta `./instalar.sh --deb` o `./instalar.sh --tar`. Los resultados se guardan en `dist/`. El archivo comprimido contiene la estructura `usr/`. Puedes extraerlo en una carpeta temporal y probar `./usr/bin/pulso-rs --check` desde allí. Los binarios generados en este equipo requieren Linux x86-64, glibc 2.35 o posterior y libgcc. Para la ventana también se necesita libxkbcommon. En otras arquitecturas, compila desde el repositorio.

## Escritorios y barras

| Entorno | Integración |
| --- | --- |
| COSMIC | Applet con minigráficas, historial y ajustes |
| Waybar | Módulo continuo con uso, temperatura, descarga, subida, colores y avisos |
| GNOME Shell y KDE Plasma sobre Wayland | Ventana independiente. Faltan la extensión de GNOME y el widget de Plasma para alojarlo en sus paneles |
| Otros consumidores | JSON independiente de la interfaz gráfica |

Para Waybar, incorpora el objeto de `data/waybar.jsonc` a tu configuración y añade `"custom/pulso"` a la lista de módulos que prefieras. Si la barra no encuentra `pulso-rs`, usa la ruta absoluta del ejecutable en las dos órdenes. Deja el módulo sin `interval` para mantener un solo lector. Un clic abre una ventana independiente, que realiza sus propias lecturas mientras está abierta.

## Lecturas y ajustes

- `--check` imprime una muestra legible con los dispositivos detectados.
- `--json` devuelve una muestra de CPU, GPU y RAM. Cada objeto contiene `usage_percent`, `temperature_c`, `used_gib` y `total_gib`. Las cifras de memoria de la GPU corresponden a su VRAM. El campo `network` incluye `download_mbps` y `upload_mbps`. Los datos no disponibles se indican con `null`.
- `--stream` emite una muestra JSON por línea. `--waybar` devuelve el formato de módulo de Waybar. Ambos leen los cambios de configuración en la siguiente actualización y terminan cuando se cierra la tubería.
- `--bench` mide diez actualizaciones de sensores y dibujo de la barra de 24 píxeles en memoria con la configuración activa. Usa el tiempo de CPU del hilo principal y la memoria residente del proceso. Excluye el compositor y el desplegable.

El engranaje permite elegir el orden, la visibilidad de cada lectura, los iconos, los nombres, las minigráficas, los separadores, los colores, la opacidad, la letra, el espaciado y los umbrales de aviso. Al guardar se escribe `$XDG_CONFIG_HOME/pulso-rs/config.toml` o `~/.config/pulso-rs/config.toml`. Ahí también puedes personalizar los colores con valores hexadecimales `#RRGGBB`, incluido el fondo. Reinicia el applet tras modificar el fichero a mano.

En **Ajustes → Aspecto → Tema de la ventana**, **Común** usa la paleta de las otras aplicaciones. Pulso busca el primer `theme.toml` válido en las carpetas de configuración de Pulso, Clip, Shot, Clock y el gestor de archivos, en ese orden. Vuelve a leerlo al abrir el desplegable o iniciar la ventana. Si prefieres otro tema solo para Pulso, elige Ciruela, Cobre, Cereza, Grafito o Noche. Cambiar el tema conserva los colores de las lecturas, la barra y los avisos. Cancelar descarta la vista previa.

El refresco admite 0,5, 1, 2, 5 o 10 segundos. El historial de la interfaz cubre hasta 15 minutos y solo se conserva en memoria. Las gráficas permiten elegir 1, 5 o 15 minutos y alternar entre uso y temperatura. El panel permite ocultar métricas sin perder su historial en el desplegable.

En **Panel** puedes mostrar u ocultar la descarga y la subida por separado. En **Aspecto** puedes elegir sus colores. La tarjeta Red mantiene las dos curvas en una escala común en Mb/s, incluso al seleccionar la vista de temperatura de los otros componentes. El dato es el tráfico real del equipo, incluido el de la red local. Pulso no ejecuta pruebas de velocidad.

Las velocidades se calculan con la diferencia de bytes recibidos y enviados entre dos muestras y el tiempo transcurrido. Se suman los adaptadores con dispositivo físico en `/sys/class/net` para excluir el tráfico duplicado de puentes, túneles y contenedores. La detección se repite cada 30 segundos. Si solo hay interfaces virtuales, la velocidad se muestra como ausente.

El eje horizontal abarca siempre el periodo seleccionado. La parte izquierda queda vacía mientras se reúne historial. La línea se interrumpe cuando falta una lectura y las gráficas conservan los picos y valles de cada columna. El pie muestra el máximo del periodo visible. Pasa el ratón por la curva para consultar el valor y la antigüedad de una muestra.

El uso de CPU se obtiene por diferencias de `/proc/stat`. La memoria usada equivale al total menos la disponible en `/proc/meminfo`. Las temperaturas proceden de hwmon y de NVML. Puedes elegir el máximo o la media de los módulos de RAM que tengan sensor. Si no hay lectura se muestra una raya.

El índice de GPU comienza en 0. Se enumeran primero las NVIDIA, luego las AMD y después las demás, ordenadas por número de tarjeta DRM dentro de cada grupo. NVIDIA requiere acceso al controlador y a NVML. Para el resto se usan los contadores que exponga el controlador en sysfs, como `gpu_busy_percent`. No se lanzan órdenes externas en cada muestra. La disponibilidad del uso, la temperatura y la VRAM depende del hardware y del controlador.

## Verificación

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
target/release/pulso-rs --check
target/release/pulso-rs --bench
```

Para generar las vistas con datos simulados, ejecuta `mkdir -p dist` y después `SNAPSHOT_DIR="$PWD/dist" cargo test --locked vistas`. Antes de publicar, comprueba el panel real, el desplegable y la selección de GPU en los escritorios y equipos de destino.
