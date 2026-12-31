<div align="center">

<img src="app/icons/128x128@2x.png" width="96" alt="Arka" />

# Arka

**Copias de seguridad de las bases de datos y los ficheros de tus servidores, guardadas en tu equipo.**

🌐 **[arka-dev.com](https://arka-dev.com)**

[![CI](https://github.com/josAlba/Arka/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/josAlba/Arka/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/josAlba/Arka?include_prereleases&label=release)](https://github.com/josAlba/Arka/releases)
[![Licencia](https://img.shields.io/badge/licencia-GPL--3.0-blue)](LICENSE)
[![Plataformas](https://img.shields.io/badge/plataformas-macOS%20%7C%20Windows%20%7C%20Linux-informational)](https://github.com/josAlba/Arka/releases)
[![Rust](https://img.shields.io/badge/Rust-Tauri%202-orange?logo=rust)](https://tauri.app)
[![React](https://img.shields.io/badge/React-19-61dafb?logo=react&logoColor=white)](https://react.dev)

</div>

![Esquema principal: servidores, este equipo y los destinos, con una copia en curso](docs/ui/screenshots/16x-schematic-destinations.png)

## Qué es

Arka es un **software de copias de seguridad completo** para tus servidores, que corre en tu propio equipo (por ejemplo, un Mac mini siempre encendido). Copia **bases de datos** (MySQL/MariaDB, PostgreSQL, MongoDB, Redis y SQLite, también dentro de contenedores Docker) y **ficheros** (por SFTP —también a través de un bastión—, FTP/FTPS, de carpetas locales, discos extraíbles o volúmenes Docker), lo comprime, lo verifica y lo guarda como **versiones** en uno o varios **destinos**: este equipo, un disco externo, un pendrive, un NAS, un servidor SFTP/FTP, WebDAV o almacenamiento compatible con S3 (Amazon S3, Cloudflare R2, Backblaze B2, MinIO…), cifradas con contraseña si quieres. Las carpetas grandes se pueden copiar en modo **incremental deduplicado**: solo se lee y se guarda lo que ha cambiado. Tú decides cuándo se copia, cuántas versiones se guardan en cada destino y desde dónde restaurar: una base de datos, unos ficheros o un servidor entero a un momento concreto.

Además es un **banco de trabajo para tus servidores**, sin instalar nada en ellos:

- **Repositorios Git** de cada servidor, con su grafo de commits, `fetch`, `pull` y `checkout` (con copia previa antes de lo destructivo).
- **Terminal** por SSH en pestañas, y **explorador de ficheros** con subida y descarga arrastrando, editor de texto y las versiones anteriores de cada fichero en tus copias.
- **Contenedores Docker**: estado y consumo en vivo, logs y reiniciar, parar o arrancar con confirmación.
- **Explorador de datos** de cualquier volcado (como hoja de datos o con SQL de solo lectura) sin tocar el servidor.
- **Avisos** de copias fallidas, servidores caídos o poco espacio, en un centro de notificaciones, por email o por webhook.

Todo se ve en un **esquema vivo**: cada servidor se une con una línea a este equipo y de ahí a sus destinos, y el color y el movimiento de cada línea dicen si se está copiando, si está al día, si hay un aviso o si algo ha fallado.

## Capturas

En **Convergente**, las líneas conectan los recursos con el equipo y sus destinos. En **Radial**, los grupos ocupan sectores alrededor del equipo. Cambia de vista abajo a la izquierda. Cada modo conserva su propia distribución.

| Convergente · tema claro | Radial · tema oscuro |
|---|---|
| ![Copias y destinos en tema claro](docs/ui/screenshots/16x-schematic-destinations-light.png) | ![Grupos y destinos en torno al Mac](docs/ui/screenshots/30x-radial-dark.png) |

| Restaurar un servidor a un momento | Contenedores Docker |
|---|---|
| ![Asistente de restauración: elegir el momento](docs/ui/screenshots/5x-restore-2-when.png) | ![Pestaña Contenedores](docs/ui/screenshots/9x-containers-servers.png) |
| **Explorar los datos de un volcado** | **Panel rápido de la barra de menús** |
| ![Explorador de datos](docs/ui/screenshots/10x-explorer-data.png) | ![Panel rápido](docs/ui/screenshots/15x-tray-panel-dark.png) |

### Mapas con muchas copias

Con más de 12 servidores o 24 recursos, al alejar el zoom por debajo del 42 % aparece el **Índice de tareas**. Busca por servidor o recurso y pulsa Intro para acercarte al primer resultado. Usa **Ver todo** para recuperar la vista general.

| 30 servidores · Convergente | 60 tareas · Radial |
|---|---|
| ![Índice de tareas en convergente](docs/ui/screenshots/dense-convergente-light.png) | ![Índice de tareas en radial](docs/ui/screenshots/dense-radial-light.png) |

Hay muchas más en [`docs/ui/screenshots/`](docs/ui/screenshots/).

## Funciones

### Copias

- **Bases de datos MySQL/MariaDB** con un volcado nativo dentro de una transacción consistente (sin necesitar `mysqldump`), con vistas, rutinas, triggers y eventos, selección de tablas y exclusión de los datos de algunas.
- **PostgreSQL** con `pg_dump`, y restauración con `psql`.
- **MongoDB** con `mongodump`/`mongorestore`, **Redis** (el RDB tras `BGSAVE`, con restauración guiada) y ficheros **SQLite** (copia coherente aunque se esté escribiendo).
- **Túnel SSH** para llegar a una base de datos que solo escucha en el propio servidor, y **bastión SSH** (`ProxyJump`) para llegar a un servidor SFTP, cada uno con su huella confirmada.
- **Ficheros** por SFTP, FTP/FTPS o desde una carpeta local, con filtros *glob* y ficheros **`.arkaignore`** (sintaxis de `.gitignore`) en el propio origen. Se comprimen en *streaming*, sin copia temporal del árbol.
- **Orígenes en volúmenes extraíbles** (pendrive, disco externo) reconocidos por su UUID, con la programación «Al conectarlo».
- **Bases de datos dentro de contenedores Docker** (MySQL/MariaDB y PostgreSQL), volcadas con `docker exec`, y **volúmenes Docker**, opcionalmente con el contenedor en pausa durante la copia.
- **Copias incrementales deduplicadas** de ficheros: cada versión se restaura completa, pero solo se lee del servidor y se guarda lo que cambió, en fragmentos compartidos por todas las tareas del destino, con compactación del espacio liberado. Se recuperan sin Arka con `arka-restore`.
- **Versiones `.zip` verificadas** (CRC y SHA-256) con `manifest.json` y un **índice** con los metadatos de cada fichero y cada tabla: informe de la versión, búsqueda de un fichero en todas las versiones y comparación entre dos versiones.
- **Escritura atómica** en todos los destinos: nunca queda una versión a medias con su nombre definitivo.

### Destinos y retención

- **Varios destinos por tarea**: este equipo, discos externos, pendrives, NAS (SMB/NFS montado), SFTP, FTP/FTPS, WebDAV y S3-compatibles (Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, MinIO). Un destino principal y cero o más copias; las copias para un destino desconectado quedan **pendientes** y se entregan al volver (por ejemplo, al enchufar el pendrive).
- **Cifrado con contraseña por destino** con [`age`](https://age-encryption.org) y **clave de recuperación** de 24 palabras. Las copias programadas no necesitan la contraseña y se pueden descifrar sin Arka con la CLI `age`.
- **Retención** por tarea y por destino: últimas *N*, últimos *D* días, GFS (diarias, semanales, mensuales y anuales), espacio máximo y mínimo garantizado, con versiones protegidas. **Una copia fallida nunca borra versiones.**
- **Espacio máximo por destino**, **transferencia** de las copias de un destino a otro (moviéndolas o copiándolas, con verificación antes de borrar nada) y **velocidad medida** de cada destino, con la recomendación de cuál usar como principal.
- **Límite de ancho de banda** general, por destino y por servidor, con franjas horarias («de 9 a 18 h»).
- **Recuperar Arka desde las copias**: cada destino guarda una instantánea de la configuración, así que basta el disco y la contraseña para reinstalar Arka o llevarla a otro equipo.

### Restauración

- **Restaurar una base de datos** en la original o en una nueva, completa o solo algunas tablas.
- **Restaurar ficheros** en una carpeta de este equipo o de vuelta al servidor, con política de conflictos.
- **Restaurar un servidor a un momento**: su base de datos y sus ficheros a la vez, con las versiones más cercanas.
- **Copia previa** automática del estado actual antes de reemplazar nada, con un botón para deshacer.
- **Pruebas de restauración** periódicas: Arka restaura de verdad una versión de cada tarea en un entorno temporal y comprueba que coincide con su índice.
- **Explorar los datos de un volcado** convirtiéndolo en una base SQLite temporal de solo lectura: hoja de datos, filtros y consultas SQL, sin tocar ningún servidor.

### Programación y vigilancia

- **Tareas programadas** (cron, intervalo, selector visual o «Al conectarlo») que corren aisladas y en paralelo, con límites de concurrencia global y por servidor, reintentos, recuperación de las copias perdidas y un **calendario** semanal.
- **Scripts antes y después** de cada copia, **condiciones de ejecución** (solo con corriente, sin redes de uso medido) y despertar el equipo antes de una copia programada.
- **Registro** de copias y de actividad, con mapa de calor, cronograma de fases y log de cada ejecución, y **gráficas** de tamaño, duración y crecimiento del espacio con la previsión de cuándo se llena.
- **Centro de notificaciones**, notificaciones del sistema, **webhook** y **email** (SMTP), además de un **informe periódico**.
- **Verificación periódica** de las versiones guardadas y **reconstrucción del registro** escaneando los destinos.
- **Vigilancia del espacio libre** en los servidores y en los destinos, con aviso de que la próxima copia no cabe.

### Herramientas sobre los servidores

- **Contenedores Docker** por SSH, sin instalar nada en el servidor: estado, consumo en vivo e histórico, grupos propios y acciones (reiniciar, parar, arrancar, logs) siempre confirmadas. La monitorización se activa por servidor.
- **Explorador de ficheros** por SFTP, FTP/FTPS o local: subir y descargar arrastrando, editar ficheros de texto con detección de conflictos y ver las versiones anteriores de un fichero en las copias.
- **Terminal** por SSH (o la shell local) en pestañas dentro de la app.
- **Vista Git** de los repositorios del servidor, con el grafo de commits y, por SSH, `fetch`, `pull` y `checkout` con confirmación y copia previa.

### Interfaz

- **Esquema animado** con grupos de servidores, colores e iconos propios, una disposición personal que se guarda, zoom semántico y paleta de comandos (⌘K).
- **Arka en segundo plano**: icono en la barra de menús o el área de notificación con un panel rápido, pausa de las copias, inicio con la sesión y anti-reposo mientras copia.
- **Exportar e importar la configuración en XML**, con los secretos excluidos o cifrados con una contraseña, e **importar servidores desde `~/.ssh/config`**.
- Tema oscuro y claro, movimiento reducido y navegación por teclado.

## Descargas e instalación

Los instaladores de cada versión están en [Releases](https://github.com/josAlba/Arka/releases).

| Sistema | Fichero |
|---|---|
| macOS 13+ (Apple Silicon e Intel) | `Arka_<versión>_universal.dmg` |
| Windows 10/11 (x64) | `Arka_<versión>_x64-setup.exe` |
| Linux x64 (cualquier distribución) | `Arka_<versión>_amd64.AppImage` |
| Linux x64 (Debian, Ubuntu y derivadas) | `Arka_<versión>_amd64.deb` |
| Recuperar copias sin Arka (línea de órdenes) | `arka-restore-*` (ver más abajo) |

Los instaladores de Windows y Linux **no están firmados**, y el de macOS está firmado con el certificado propio de Arka (no con uno de Apple), así que el sistema avisa la primera vez:

- **macOS**: abre el `.dmg` y arrastra Arka a *Aplicaciones*. La primera vez, haz clic derecho sobre Arka → **Abrir** → **Abrir**. Si dice que la app «está dañada», ejecuta:

  ```bash
  xattr -cr /Applications/Arka.app
  ```

  Cuando macOS pida acceso al llavero, pulsa **Permitir siempre**: todas las versiones llevan la misma firma, así que el llavero no vuelve a preguntar al actualizar. Gatekeeper seguirá avisando de que el desarrollador no está identificado, porque el certificado no es de Apple (sin notarización).

- **Windows**: si aparece SmartScreen, pulsa **Más información** → **Ejecutar de todas formas**. El instalador es por usuario y no pide permisos de administrador.
- **Linux (AppImage)**:

  ```bash
  chmod +x Arka_*_amd64.AppImage
  ./Arka_*_amd64.AppImage
  ```

- **Linux (.deb)**:

  ```bash
  sudo apt install ./Arka_*_amd64.deb
  ```

  En Linux, Arka guarda las contraseñas en el llavero del escritorio (Secret Service: GNOME Keyring o KWallet), que debe estar instalado y desbloqueado. El icono de la bandeja necesita AppIndicator (en GNOME, la extensión *AppIndicator*).

### Recuperar copias incrementales sin Arka

Las versiones zip se abren con cualquier descompresor (las cifradas, antes, con la CLI [`age`](https://age-encryption.org)). Las **incrementales** (deduplicadas) se guardan en fragmentos y necesitan `arka-restore`, una herramienta de línea de órdenes que se publica en cada release (`arka-restore-macos-universal`, `arka-restore-windows-x86_64.exe` y `arka-restore-linux-x86_64`, con su `.sha256`) y que Arka copia también en `.arka/dedup/tools/` de cada disco o pendrive de destino. No necesita Arka ni red; un destino remoto se descarga antes entero (por ejemplo con `rclone`).

```bash
arka-restore list /Volumes/Backup                                    # tareas y versiones
arka-restore ls /Volumes/Backup 2026-11-26_031500                    # ficheros de una versión
arka-restore restore /Volumes/Backup web-01/files-www/2026-11-26_031500 ~/Recuperado
arka-restore restore /Volumes/Backup 2026-11-26_031500 ~/Recuperado --include 'docs/**'
arka-restore check /Volumes/Backup --read-data                       # comprobar el repositorio
```

Si el destino está cifrado, pide la contraseña (o las 24 palabras de la clave de recuperación); para scripts acepta `--password-file`, `--recovery-key-file`, `--identity` y las variables `ARKA_RESTORE_PASSWORD` y `ARKA_RESTORE_RECOVERY_KEY`. Comprueba cada fragmento y el SHA-256 de cada fichero restaurado. `arka-restore --help` lo explica todo, y el formato está documentado en [`docs/format/arka-dedup-1.md`](docs/format/arka-dedup-1.md).

Para copiar bases de datos PostgreSQL hace falta `pg_dump` (y `psql` para restaurar) en este equipo: por ejemplo, `brew install libpq` en macOS o `sudo apt install postgresql-client` en Linux. Para MongoDB, las *MongoDB Database Tools* (`mongodump` y `mongorestore`; `brew install mongodb-database-tools` en macOS).

## Compilar desde el código

Requisitos: [Rust](https://rustup.rs) stable (`rust-toolchain.toml`), Node LTS y [pnpm](https://pnpm.io), y Docker para los tests de integración. En Linux, además, las dependencias de Tauri y de D-Bus:

```bash
sudo apt install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev \
  libxdo-dev libssl-dev libdbus-1-dev patchelf pkg-config build-essential
```

```bash
# Backend
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                       # unitarias (dominio + aplicación)
cargo test --workspace -- --ignored          # integración con Docker (testcontainers)

# Frontend (desde ui/)
pnpm install
pnpm lint && pnpm typecheck
pnpm test                                    # vitest
pnpm test:e2e                                # playwright

# App completa (desde ui/)
pnpm tauri dev                               # desarrollo con recarga en caliente
pnpm tauri build                             # binario de distribución

# Regenerar tipos IPC (tras cambiar un comando o DTO en Rust)
cargo run -p arka-app --example export-bindings
```

Solo la interfaz, con un backend simulado en el navegador: `cd ui && pnpm install && pnpm dev` y abre http://localhost:5173. Para probar la app completa con datos aislados, consulta [CONTRIBUTING.md](CONTRIBUTING.md).

## Arquitectura

Backend 100 % Rust con **DDD + CQRS + arquitectura hexagonal** (puertos y adaptadores) y principios SOLID. La regla de dependencias la impone el compilador, porque cada capa es un crate, y una prueba de arquitectura la comprueba en cada ejecución de los tests.

```mermaid
flowchart LR
    UI["ui/<br/>React · Motion · React Flow"] -- IPC tipado --> APP["app/<br/>Tauri 2 · composition root"]
    APP --> INFRA["crates/infrastructure<br/>adaptadores"]
    APP --> APPL["crates/application<br/>CQRS · puertos"]
    INFRA --> APPL
    INFRA --> ENG["crates/engines<br/>protocolos y formatos"]
    INFRA --> PLAT["crates/platform<br/>FFI del sistema"]
    INFRA --> DEDUP["crates/dedup<br/>formato incremental"]
    CLI["crates/restore-cli<br/>arka-restore"] --> DEDUP
    APPL --> DOM["crates/domain<br/>agregados · reglas"]
```

| Crate / carpeta | Responsabilidad |
|---|---|
| `crates/domain` | Entidades, agregados, value objects, eventos y servicios de dominio (retención, programación…). Sin I/O. |
| `crates/application` | Comandos, consultas, handlers, buses, puertos (traits) y proyectores. |
| `crates/engines` | Motores de bajo nivel: volcados, zip, SFTP, FTP, túneles SSH, Docker, Git y conversión de volcados a SQLite. |
| `crates/infrastructure` | Adaptadores: SQLite con outbox y read models, conectores, destinos, cifrado, scheduler, executor y llavero. |
| `crates/platform` | FFI con el sistema (energía, red, despertar y VSS): el único crate con `unsafe`. |
| `crates/dedup` | Formato de los repositorios incrementales deduplicados: troceado, paquetes, índice y árboles. Síncrono y sin red. |
| `crates/restore-cli` | `arka-restore`, la herramienta para recuperar las copias sin Arka. |
| `crates/time` | `arka-time`: fechas y horas sobre `jiff` y los formatos que se guardan. |
| `app` | Binario Tauri: composition root, comandos IPC, eventos y bandeja. |
| `ui` | Interfaz en React 19 + TypeScript. `ui/src/bindings.ts` se genera desde Rust. |

El diseño completo está en el **[SDD](docs/SDD.md)** y las decisiones de arquitectura, en **[docs/adr/](docs/adr/)**.

## Seguridad

- Las contraseñas y frases de paso se guardan en el **almacén seguro del sistema** (llavero de macOS, Administrador de credenciales de Windows o Secret Service en Linux); en la base de datos de Arka solo hay referencias. En macOS van todas en un único elemento del llavero, así que el sistema pide permiso una sola vez.
- **Cifrado opcional por destino** con `age` y una contraseña: las copias se cifran con la clave pública, la identidad privada vive cifrada en el propio destino y una clave de recuperación permite fijar una contraseña nueva.
- **Huellas SSH (también la del bastión) y certificados FTPS y de las bases de datos confirmados la primera vez** (TOFU), sin enviar credenciales antes de confirmarlos: si cambian, las copias de ese servidor se bloquean y se avisa.
- Las copias incrementales también se cifran en los destinos que cifran, y la herramienta `arka-restore` las recupera sin Arka.
- Logs sin credenciales, versiones verificadas con SHA-256 y *capabilities* mínimas de Tauri.

Para informar de una vulnerabilidad, consulta [SECURITY.md](SECURITY.md).

## Roadmap

Lo siguiente previsto (ver las [issues abiertas](https://github.com/josAlba/Arka/issues)):

- Destinos **Google Drive**, **Dropbox** y **OneDrive**.
- Copias de bases de datos **SQL Server**.
- **Actualizaciones automáticas**.

## Contribuir

Las contribuciones son bienvenidas. Antes de empezar, lee **[AGENTS.md](AGENTS.md)** (reglas de arquitectura, convenciones y definición de «hecho», iguales para personas y para agentes de IA) y **[CONTRIBUTING.md](CONTRIBUTING.md)** (entorno, ramas y flujo de PR).

## Licencia

Arka es software libre bajo la licencia **[GPL-3.0](LICENSE)**.
