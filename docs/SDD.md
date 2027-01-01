# SDD — Arka Backup

> **Software Design Document** · versión 0.5 · 2026-11-28 · estado: *borrador para validar*
>
> Nombre en clave del producto: **Arka** (arka = cofre donde se guarda lo valioso).
> Este documento es la **fuente de verdad** del diseño. Cualquier cambio de arquitectura se refleja aquí antes de implementarse (ver `AGENTS.md`).
>
> **Cambios en la v0.5** ([ADR-013](adr/0013-copias-incrementales-deduplicadas.md), formato en [`docs/format/arka-dedup-1.md`](format/arka-dedup-1.md))
> - **Copias incrementales deduplicadas** para las tareas de ficheros (RF-66): cada versión sigue siendo completa al restaurar, pero solo se lee del servidor y se guarda lo que ha cambiado, en **fragmentos** agrupados en **paquetes** compartidos por todas las tareas del destino (§6.3.3, §10.15, §12.4). El zip sigue siendo el modo por defecto.
> - **Compactación** de los repositorios deduplicados tras la retención, con espacio **físico** frente a **lógico** y la cuota del destino teniendo en cuenta los fragmentos compartidos (§7.5, §10.16).
> - **Límite de ancho de banda** general, por destino y por servidor, con franjas horarias (RF-67, §10.17).
> - **`arka-restore`**: herramienta independiente para recuperar copias incrementales sin Arka (RF-68, §16.4).
>
> **Cambios en la v0.4** ([ADR-011](adr/0011-destinos-de-guardado-y-cifrado.md))
> - **Varios destinos de guardado** por tarea: este Mac, discos externos, pendrives, NAS, SFTP, FTP/FTPS, WebDAV, S3-compatibles (Amazon S3, Cloudflare R2, Backblaze B2, MinIO…), Google Drive, Dropbox y OneDrive (§6.11).
> - Cada tarea tiene un destino **principal** y cero o más **copias**. Las copias a destinos desconectados quedan **pendientes** y se entregan al volver, por ejemplo al enchufar el pendrive (§10.6).
> - **Cifrado con contraseña por destino**, local o remoto, con `age`: las copias programadas no necesitan la contraseña y se pueden recuperar sin Arka (§16.1). Sustituye al antiguo RF-24.
> - El esquema gana una **cuarta columna** con los destinos y el icono de cada tipo (§14.3).
> - Nueva fase `Storing` en el pipeline (§10.2) y retención por destino (§7.4).
>
> **Cambios en la v0.3** ([ADR-010](adr/0010-monitorizacion-de-contenedores.md))
> - Nuevo contexto **Containers**: monitorización de contenedores Docker por SSH (estado, CPU, memoria, red y disco), solo lectura y sin agentes.
> - La monitorización se **activa o desactiva por servidor** (`Off`, `OnDemand` por defecto, `Always`): Arka no mantiene conexiones abiertas si nadie lo pide.
> - Nueva pestaña **Contenedores** con vista de esquema servidor → proyecto compose → contenedor (§14.8).
> - **Grupos de contenedores** creados por el usuario (con nombre, color, orden y reglas), para ordenar la vista por lo que significa cada contenedor y no por dónde corre (§6.9).
>
> **Cambios en la v0.2**
> - El destino es **este Mac**: los backups se traen de los servidores y se guardan en un repositorio local, con varias versiones.
> - Nuevo **registro** de copias y de actividad.
> - **Retención** configurable por número de copias, días, GFS, espacio máximo y versiones protegidas.
> - Los backups de **ficheros** también se comprimen y se versionan.
> - La **pantalla principal** es un esquema de servidores conectados al Mac, con líneas de estado animadas.

---

## Índice

1. [Introducción](#1-introducción)
2. [Visión, objetivos y no-objetivos](#2-visión-objetivos-y-no-objetivos)
3. [Requisitos](#3-requisitos)
4. [Decisiones de arquitectura (ADR)](#4-decisiones-de-arquitectura-adr)
5. [Arquitectura general](#5-arquitectura-general)
6. [Modelo de dominio (DDD)](#6-modelo-de-dominio-ddd)
7. [Retención de versiones](#7-retención-de-versiones)
8. [Registro](#8-registro)
9. [CQRS: comandos, consultas y proyecciones](#9-cqrs-comandos-consultas-y-proyecciones)
10. [Motor de ejecución y planificación](#10-motor-de-ejecución-y-planificación)
11. [Conectores (puertos y adaptadores)](#11-conectores-puertos-y-adaptadores)
12. [Destinos y formato de las versiones](#12-destinos-y-formato-de-las-versiones)
13. [Persistencia](#13-persistencia)
14. [Interfaz gráfica](#14-interfaz-gráfica)
15. [Contrato IPC (Tauri)](#15-contrato-ipc-tauri)
16. [Seguridad](#16-seguridad)
17. [Observabilidad](#17-observabilidad)
18. [Estrategia de pruebas](#18-estrategia-de-pruebas)
19. [Roadmap por fases](#19-roadmap-por-fases)
20. [Riesgos y preguntas abiertas](#20-riesgos-y-preguntas-abiertas)

---

## 1. Introducción

### 1.1 Propósito

Arka es una aplicación de escritorio en Rust, para macOS en primer lugar, que convierte un Mac (típicamente un **Mac mini siempre encendido**) en la central de copias de seguridad de tus servidores. Se conecta por MySQL/MariaDB, PostgreSQL, SFTP o FTP. Con **tareas programadas** que corren en paralelo y aisladas, vuelca bases de datos a `.sql` y empaqueta ficheros, lo comprime todo en `.zip` y lo guarda **en local** y, si quieres, en otros **destinos** (un disco externo, un pendrive, un NAS, un servidor SFTP o FTP, o la nube), cifrado con contraseña si lo pides, manteniendo el número de versiones que decidas en cada uno. Lleva un **registro** completo de cada copia.

La interfaz es moderna y muy visual: la pantalla principal es un **esquema vivo** de servidores conectados a este Mac, donde el color y el movimiento de cada línea dicen qué está pasando.

### 1.2 Alcance

- Dar de alta **servidores** y sus **accesos** (MySQL, PostgreSQL, SFTP, FTP/FTPS…).
- Crear **tareas de backup** sobre un recurso de un servidor (una base de datos o una ruta de ficheros), con programación, retención y opciones.
- Ejecutarlas de forma programada o manual, cada una aislada en su propia tarea o hilo.
- Guardar cada ejecución como una **versión** `.zip` en el **repositorio local** del Mac y en los demás **destinos** de la tarea (discos, pendrives, NAS, SFTP, FTP o la nube), cifrada con contraseña si el destino lo pide. Las tareas de ficheros pueden guardarla en modo **incremental deduplicado** (§6.3.3): solo se lee y se guarda lo que ha cambiado.
- Aplicar la **política de retención** (cuántas versiones se mantienen).
- Mantener el **registro** de versiones y de actividad.
- Mostrarlo todo en tiempo real en el **esquema** animado.
- Ver los **contenedores Docker** de cada servidor (estado y consumo) en su propio esquema, cuando el usuario active la monitorización de ese servidor (fase 2).
- **Restaurar** (MVP): una base de datos, unos ficheros o **las dos cosas a la vez** desde un mismo punto en el tiempo (§6.12, §10.7, §14.9).

### 1.3 Glosario (lenguaje ubicuo)

| Término (ES) | Identificador | Definición |
|---|---|---|
| Este Mac | `LocalNode` | La máquina donde corre Arka. Construye y verifica todas las copias, y es su destino por defecto. |
| Servidor | `Server` | Una máquina remota (o local) identificada por su host. |
| Grupo de servidores | `ServerGroup` | Agrupación de servidores con nombre, color y orden (p. ej. *Producción*, *Clientes*, *Staging*). Cada servidor pertenece **como mucho a uno**; las etiquetas libres (`tags`) siguen existiendo aparte. No confundir con `ContainerGroup` (§6.9), que agrupa contenedores. |
| Apariencia | `Appearance` | Color de identidad e icono (de la biblioteca o una imagen subida) de un servidor o un grupo (§6.10.1). Lo que no se elige se hereda. |
| Color de identidad | `IdentityColor` | Un **tono** (OKLCH) de la paleta de 12 o libre, fuera de los rojos y ámbares de estado. Pinta las líneas, partículas y nodos de un servidor; el estado se expresa con la tonalidad (§14.3). |
| Acceso | `Access` | Una forma de entrar a un servidor: MySQL, PostgreSQL, SFTP, FTP o Local. Un servidor puede tener varios. |
| Recurso | `Source` | Lo que se copia de un servidor: una **base de datos** (con selección de tablas) o una **ruta de ficheros** (con filtros). |
| Tarea de backup | `BackupPlan` | Un recurso + programación + retención + opciones. Corresponde a **una línea** del esquema. |
| Programación | `Schedule` | Cuándo se ejecuta: manual, cron o intervalo. |
| Ejecución | `BackupRun` | Una instancia concreta de una tarea ejecutándose o ya ejecutada. |
| Fase | `RunPhase` | `Preparing → Extracting → Compressing → Verifying → Storing → Cataloging → Retention → Cleanup`. |
| Versión | `BackupVersion` | El `.zip` resultante de una ejecución correcta, guardado en el repositorio local. |
| Repositorio | `Repository` | La estructura de carpetas con las versiones dentro de un destino (§12). Cada destino tiene la suya. |
| Destino | `Destination` | Un lugar donde se guardan versiones: este Mac, un disco externo, un pendrive, un NAS, un servidor SFTP/FTP, WebDAV o la nube (S3, R2, Drive…). Tiene tipo, icono y estado de conexión. |
| Destino de una tarea | `PlanTarget` | Un destino asignado a una tarea, con su papel (`Primary` o `Copy`) y su retención. Cada tarea tiene exactamente un principal. |
| Copia | `VersionCopy` | La presencia de una versión en un destino: `Pending`, `Available`, `Missing`, `Corrupt`, `Failed` o `Deleted`. |
| Copia pendiente | `CopyState::Pending` | Copia que aún no se ha entregado porque su destino no estaba disponible (p. ej. el pendrive desenchufado). La entrega el sincronizador al volver. |
| Cifrado de destino | `DestinationEncryption` | Cifrado `age` con contraseña de las copias de un destino. Se cifra con la clave pública; la contraseña solo hace falta para descifrar. |
| Retención | `RetentionPolicy` | Reglas sobre cuántas versiones se conservan y cuáles se eliminan. |
| Protegida | `pinned` | Versión marcada a mano que la retención nunca borra, en ningún destino. |
| Registro | `Catalog` + `ActivityLog` | Historial de versiones (qué hay guardado) y de actividad (qué ha pasado). |
| Salud | `ServerHealth` | `Online`, `Degraded`, `Offline` o `Unknown`. |
| Acceso Docker | `Access::Docker` | Forma de leer el motor Docker de un servidor: por SSH (socket reenviado) o local. |
| Monitorización | `MonitoringMode` | Si Arka vigila los contenedores de un servidor: `Off` (sin conexión), `OnDemand` (solo mientras se mira) o `Always` (también en segundo plano). |
| Contenedor | `Container` | Un contenedor Docker observado en un servidor. Arka no lo controla: solo lo observa. |
| Proyecto compose | `ComposeProject` | Agrupación de contenedores por la etiqueta `com.docker.compose.project`. |
| Inventario de contenedores | `ContainerInventory` | Lo último que se sabe de los contenedores de un servidor y de su estado. |
| Métricas | `ContainerMetrics` | CPU, memoria, red y E/S de un contenedor en un instante. Telemetría: las muestras no se guardan; solo su **histórico agregado** (puntos de 1 min durante 24 h y de 1 h durante 30 días, §10.5). |
| Acción sobre un contenedor | `ContainerAction` | Reiniciar, parar o arrancar un contenedor (o abrir sus logs), siempre confirmado por el usuario y auditado (RF-32). |
| Contenedor de BD | `DbContainer` | Una base de datos dentro de un contenedor Docker, copiada con `docker exec` (RF-33). |
| Grupo | `ContainerGroup` | Agrupación creada por el usuario para ordenar contenedores (p. ej. "Tienda online", "Monitorización"). Puede reunir contenedores de varios servidores. |
| Regla de pertenencia | `MembershipSelector` | Criterio **estable** que dice qué contenedores entran en un grupo: por nombre, por servicio o proyecto compose, o por patrón. Nunca por el id de Docker, que cambia al recrear el contenedor. |
| Modo de copia | `VersionFormat` | Cómo guarda una tarea de ficheros sus versiones: **copia completa (zip)** (`Zip`, por defecto) o **incremental deduplicada** (`Dedup`). Las BD siempre en zip (§6.3.3). |
| Copia incremental deduplicada | `VersionFormat::Dedup` | Versión que solo lee del origen los ficheros cambiados y solo guarda los **fragmentos** que el destino no tenía. Al restaurar es una versión completa, como un zip. |
| Fragmento | `Chunk` / `ChunkId` | Trozo de un fichero (512 KiB–8 MiB, cortado por contenido con FastCDC) que se guarda una sola vez por destino. Su id es un HMAC-SHA256 con la clave de deduplicación, nunca el SHA-256 del contenido. |
| Paquete | `Pack` / `PackId` | Fichero de ~32 MiB que agrupa fragmentos comprimidos en un repositorio deduplicado. Su id es el SHA-256 del fichero guardado. |
| Índice del repositorio | `index/*.idx` | Dónde está cada fragmento (paquete y posición). Es la unión de sus **segmentos**; este equipo guarda una **caché** (§12.4). |
| Árbol de la versión | `VersionTree` (`.tree.zst`) | La versión deduplicada: su índice (§12.3, formato 3) con la lista de fragmentos de cada fichero. Que exista en el destino es lo que la confirma. |
| Repositorio deduplicado | `DedupRepository` | `.arka/dedup/` de un destino: paquetes, índice, claves y candados, compartidos por todas sus tareas incrementales. Convive con las versiones zip. |
| Clave de deduplicación | `DedupKey` | 32 bytes por instalación de Arka, en el llavero; de ella salen los ids de los fragmentos y los cortes. Viaja cifrada en los destinos que cifran (`key.age`). Una clave nueva es otra **época**. |
| Compactación | `Prune` | Trabajo de segundo plano que borra los paquetes que ya no usa ningún árbol y rehace los que están casi vacíos (§10.16). |
| Espacio físico / lógico | `physical` / `logical` | Lo que ocupa de verdad un repositorio deduplicado frente a lo que ocuparían sus versiones sin deduplicar. **Bytes nuevos**: lo que añadió una versión; **reutilizados**: lo que ya estaba. |
| Límite de ancho de banda | `BandwidthPolicy` | Velocidad máxima de subida y de bajada, general, por destino o por servidor, con franjas horarias opcionales (§10.17). |
| Herramienta de recuperación | `arka-restore` | CLI independiente que lista, restaura y exporta a zip versiones incrementales sin Arka (§16.4). |

---

## 2. Visión, objetivos y no-objetivos

### 2.1 Visión

> "Abro Arka y en un segundo veo qué servidores están a salvo, cuál se está copiando ahora mismo y cuál necesita atención."

### 2.2 Objetivos

1. **Fiabilidad**: una copia que falla lo hace de forma visible, explicada y sin dejar basura. No hay versión registrada sin verificación, y **un fallo nunca borra versiones antiguas**.
2. **Claridad visual**: el estado del sistema se entiende sin leer (color, movimiento y forma). La animación comunica estado; no es decoración.
3. **Control de versiones**: el usuario decide cuántas versiones mantener y ve el espacio que ocupan.
4. **Trazabilidad**: todo queda en el registro (cuándo, qué, cuánto ocupa, cuánto tardó, resultado y checksum).
5. **Extensibilidad**: un conector nuevo no toca el dominio (OCP).
6. **Aislamiento**: una ejecución que falla, se cuelga o hace *panic* no afecta a las demás.
7. **Seguridad**: los secretos están en el llavero de macOS y nunca en claro en disco, y cualquier destino puede guardar las copias cifradas con contraseña.

### 2.3 No-objetivos (por ahora)

- Imagen de disco completo o bare-metal.
- Incrementales de bases de datos a nivel de binlog/WAL. Los **ficheros** incrementales ya no son un no-objetivo: están diseñados como copias incrementales deduplicadas por contenido (ADR-013, §6.3.3) y planificados en la fase 4 (§19); los volcados de BD siguen siendo completos (su deduplicación queda para más adelante, tras medir con volcados reales).
- Sincronización bidireccional o copia de un disco entero bloque a bloque: la deduplicación trabaja sobre los ficheros que la tarea lista.
- Multiusuario o servidor central.
- Ser una herramienta general de sincronización de carpetas: en los destinos, Arka solo escribe y borra **sus propias versiones**.
- Orquestar contenedores (Kubernetes, Swarm) o sustituir a una plataforma de monitorización (APM, Prometheus). La vista de contenedores es de **solo lectura** y de consulta rápida; las acciones (reiniciar, parar, logs) quedan para la fase 3.

---

## 3. Requisitos

### 3.1 Funcionales

| ID | Requisito | Fase |
|---|---|---|
| RF-01 | CRUD de servidores con uno o varios accesos (MySQL/MariaDB, SFTP en la fase 1; FTP/FTPS, PostgreSQL y SQLite después). | 1–2 |
| RF-02 | Probar cada acceso: latencia, versión remota y huella SSH. | 1 |
| RF-03 | Túnel SSH para la BD (la BD solo escucha en localhost del servidor). | 2 |
| RF-04 | Crear una tarea con un asistente: Servidor → Recurso → Programación → Retención → Destinos → Opciones → Resumen. | 1 |
| RF-05 | Recurso BD: elegir esquemas y tablas, y excluir datos de tablas concretas (p. ej. `logs`, `sessions`). | 1 |
| RF-06 | Volcado `.sql` consistente (snapshot transaccional) guardado en local. | 1 |
| RF-07 | Recurso ficheros: ruta remota con *globs* de inclusión y exclusión; se conservan la estructura, los permisos y las fechas. | 1 |
| RF-08 | Comprimir cada ejecución en un `.zip` (Deflate; Zstd opcional) con `manifest.json` → una **versión**. En modo incremental (RF-66), la versión es un árbol que nombra fragmentos. | 1 |
| RF-08b | **Índice de la versión** (`index.sqlite`, §12.3) dentro del zip y al lado: metadatos completos de cada fichero (fechas, permisos, propietario y SHA-256) y de cada tabla (filas, tamaños, DDL y huella), avisos, fases y log. Habilita el informe de la versión, la búsqueda de un fichero en todas las versiones y la comparación entre versiones. | 2 |
| RF-09 | Verificar cada versión (integridad del zip + SHA-256) antes de registrarla. | 1 |
| RF-10 | Programación: cron, intervalo o selector visual (días y hora), con vista previa de las próximas ejecuciones. | 1 |
| RF-11 | Ejecución manual ("Copiar ahora") y cancelación limpia. | 1 |
| RF-12 | Ejecuciones concurrentes e independientes, con límite global y por servidor. | 1 |
| RF-13 | **Retención** por tarea (y, desde la fase 2, por destino): últimas N copias, últimos D días, GFS, espacio máximo y mínimo garantizado. | 1 (N) · 2 (resto) |
| RF-14 | Proteger o desproteger versiones manualmente; borrar versiones manualmente con confirmación. | 1 |
| RF-15 | **Registro de copias**: listado filtrable de todas las versiones con sus metadatos; exportable a CSV/JSON. | 1 |
| RF-16 | **Registro de actividad**: ejecuciones con fases, logs, borrados por retención y cambios de configuración. | 1 |
| RF-17 | **Esquema principal**: servidores → recursos → este Mac, con estado y animación en vivo. | 1 |
| RF-18 | Reintentos con *backoff* configurables por tarea. | 2 |
| RF-19 | Menú de la barra superior y arranque al iniciar sesión: la app programa copias con la ventana cerrada. | 1 |
| RF-48 | **Arka en segundo plano** (§14.15), en macOS y Windows: icono de la barra de menús o del área de notificación con la silueta del barco, que cambia según el estado (copiando, error, alertas); **panel rápido** al hacer clic (estado, copias en curso, alertas y próximas copias, con acciones); menú nativo con las acciones habituales; pausar todas las copias un tiempo; y en macOS, opción de ocultar el icono del Dock con la ventana cerrada. | 2 |
| RF-49 | **Orígenes en volúmenes extraíbles** (§6.3.1): una tarea de ficheros puede copiar una carpeta de un pendrive o disco externo, que se reconoce por el UUID del volumen (no por su nombre). Si no está conectado, la ejecución se **salta sin contar como fallo**; y con la programación **«Al conectarlo»**, Arka copia sola al enchufarlo (con un intervalo mínimo) y avisa cuando ya se puede expulsar. | 2 |
| RF-50 | **Prueba de restauración** (§10.11): de forma periódica, Arka restaura de verdad una versión de cada tarea en un entorno temporal de este equipo y comprueba que el resultado coincide con lo que dice su índice. | 3 |
| RF-51 | **Scripts antes y después de la copia** (§10.12): un comando en el servidor (o en este equipo) antes de extraer y otro al terminar, con argumentos fijos, límite de tiempo y su salida en el log. | 4 |
| RF-52 | **Condiciones de ejecución** (§10.13): no copiar con batería o en una red de datos móviles o marcada como de uso medido, y despertar el equipo del reposo antes de una copia programada. | 4 |
| RF-53 | **Informe semanal y aviso por email** (§10.14): resumen periódico (copias, fallos, espacio y crecimiento) como notificación, por email (SMTP propio) o por el webhook; y el email como canal más para las alertas. | 4 |
| RF-54 | **Calendario de copias** (§14.16): vista de semana con cuándo se ejecuta cada tarea y cuánto dura de media, solapes por servidor y destino, y arrastrar para cambiar la hora. | 4 |
| RF-55 | **Importar servidores desde `~/.ssh/config`** y usar el **agente SSH** (§14.4, §16): hosts, usuarios, puertos, claves y bastiones (`ProxyJump`), con vista previa. | 4 |
| RF-56 | **MongoDB** como origen (§11.7): `mongodump` en formato archivo comprimido y restauración con `mongorestore`, por red o por túnel SSH. | 3 |
| RF-57 | **Redis** como origen (§11.7): copia del RDB tras `BGSAVE` (por SSH) y restauración guiada. | 3 |
| RF-58 | **Volúmenes Docker** como origen (§11.7): copiar el contenido de un volumen por SSH, opcionalmente con el contenedor en pausa durante la copia. | 3 |
| RF-59 | **Ficheros abiertos en Windows** (§11.7): instantánea VSS de los volúmenes de origen locales para copiar ficheros en uso. | 4 |
| RF-60 | **Actualizaciones automáticas** (§16.3): Arka comprueba si hay una versión nueva en las releases de GitHub, la descarga, verifica su firma y se actualiza al reiniciar, sin interrumpir copias en curso. | F ✔ |
| RF-61 | **Velocidad y fiabilidad de los destinos** (§6.11.1): cada destino se clasifica por su velocidad **medida** (tortuga, lento, normal, rápido o rayo) y por su fiabilidad, con un símbolo en el esquema y en Destinos, la estimación de cuánto tardará cada copia y la recomendación de qué destino usar como principal. | 2 |
| RF-62 | **Disposición personal del esquema** (§14.3): se guardan las posiciones arrastradas (también dentro de los grupos), los plegados y el encuadre, y un botón **Restablecer** (solo visible si se ha tocado, con deshacer) vuelve a la disposición por defecto. | 2 |
| RF-63 | **Transferir un destino a otro** (§6.11.2): pasar las versiones de un destino a otro (todas o las de algunas tareas), moviéndolas o copiándolas, con verificación antes de borrar nada del origen, cambio de las tareas al destino nuevo, progreso, cancelación y reanudación; y cambiar la carpeta de un destino dentro del mismo sitio. | 2 |
| RF-64 | **Espacio máximo por destino** (§6.11.3): fijar cuánto puede ocupar Arka en cada destino; al acercarse avisa y, según se elija, libera las copias más antiguas (respetando las protegidas y el mínimo de cada tarea) o deja de guardar y avisa. | 2 |
| RF-65 | **Ficheros `.arkaignore` en el origen** (§6.3.2): un fichero al estilo `.gitignore` en cualquier carpeta del origen excluye ficheros y carpetas de la copia; Arka lo respeta al listar, lo muestra en la vista previa con la regla que excluye cada cosa y permite crearlo y editarlo desde el asistente y el explorador, con plantillas. | 2 |
| RF-66 | **Copias incrementales deduplicadas** (§6.3.3, §10.15, §12.4, ADR-013): una tarea de ficheros puede elegir el modo *Incremental deduplicada*: solo se leen del origen los ficheros cambiados (tamaño, fecha e *inode*, con lectura completa periódica), se trocean por contenido y solo se guardan en cada destino los fragmentos que no tenía, en paquetes compartidos por todas las tareas del destino, cifrados con `age` si el destino cifra y sin contraseña para copiar. Cada versión se restaura completa; retención, cuota, copias pendientes, transferencias, verificación, prueba de restauración, informe, búsqueda y comparación funcionan igual, y una **compactación** libera el espacio de las versiones borradas. Muestra bytes nuevos frente a reutilizados y espacio físico frente a lógico. Las BD siguen en zip. | 4 |
| RF-67 | **Límite de ancho de banda** (§10.17): límites de subida y bajada general, por destino y por servidor (extracción, restauraciones y explorador), con franjas horarias opcionales ("de 9 a 18 h"); la ETA lo tiene en cuenta y las medidas de velocidad de los destinos ignoran lo limitado. | 4 |
| RF-68 | **Recuperar copias incrementales sin Arka** (§16.4): formato abierto documentado (`docs/format/arka-dedup-1.md`), la CLI independiente `arka-restore` en cada release (y en los destinos de volumen), `RECOVERY.md` en cada repositorio deduplicado y "Exportar como zip" de cualquier versión incremental. | 4 |
| RF-20 | Impedir que el Mac entre en reposo mientras haya copias en curso. | 1 |
| RF-21 | Notificaciones de macOS (fallo siempre; éxito opcional) y webhook opcional. | 2 |
| RF-22b | **Exportar e importar la configuración en XML** (§9.5): servidores con sus accesos, grupos, apariencia, tareas y ajustes, todo o solo una selección; secretos excluidos por defecto o incluidos cifrados con una contraseña; importación con vista previa y resolución de conflictos. | 2 |
| RF-22 | Verificación periódica de versiones guardadas (re-hash) para detectar corrupción, en todos los destinos conectados (también las cifradas, sin pedir la contraseña). | 2 |
| RF-23 | **Restaurar una versión de BD**: en la BD original (reemplazándola) o en una BD nueva del mismo u otro servidor MySQL, completa o solo algunas tablas. | 1 |
| RF-23a | **Restaurar una versión de ficheros**: en una carpeta de este equipo o de vuelta al servidor (ruta original u otra), completa o solo una selección, con política de conflictos (saltar, sobrescribir o conservar ambos). | 1 |
| RF-23b | **Restaurar un servidor a un momento**: elegir un punto en el tiempo y restaurar a la vez su BD y sus ficheros con las versiones más cercanas, en un único trabajo con su progreso y su resultado. | 1 |
| RF-23c | **Copia de seguridad previa**: antes de reemplazar una BD o sobrescribir ficheros en el servidor, Arka hace por defecto una copia del estado actual para poder deshacer la restauración. | 1 |
| RF-24 | ~~Cifrado AES-256 opcional de las versiones.~~ Sustituido por RF-38 (ADR-011). | — |
| RF-25 | Reconstruir el registro escaneando los destinos (si se pierde `arka.db`). | 2 |
| RF-26 | ~~Réplica opcional de las versiones a un destino remoto (SFTP o S3).~~ Sustituido por RF-35 a RF-37 (ADR-011). | — |
| RF-27 | **Grupos de servidores**: crear, renombrar, colorear, reordenar y borrar grupos; mover servidores entre grupos (también arrastrando en el esquema); acciones de grupo (copiar todo ahora, activar o desactivar todas sus tareas); filtrar y agrupar por grupo en el esquema, Tareas, Registro y Servidores. | 1 |
| RF-28 | Acceso **Docker** por SSH o local, con prueba de conexión (versión del motor y nº de contenedores). | 2 |
| RF-29 | **Activar o desactivar** la monitorización de contenedores por servidor (`Off`, `OnDemand`, `Always`) y pausarla globalmente. Con `Off` no se abre ninguna conexión. | 2 |
| RF-30 | Pestaña **Contenedores** con esquema servidor → proyecto compose → contenedor, estado y métricas en vivo (CPU, memoria, red, E/S, reinicios y uptime). | 2 |
| RF-31 | Registrar en la actividad las transiciones de los contenedores (detenido, *unhealthy*, bucle de reinicios, desaparecido, Docker inaccesible) y notificarlas con `Always`. | 2 |
| RF-32 | Acciones sobre contenedores con confirmación (reiniciar, parar, arrancar, ver logs) e histórico reducido de métricas (24 h por minuto, 30 días por hora). Requieren la monitorización activa, esperan la plaza del servidor y quedan en la actividad (§10.5, ADR-010 fase 3). | 3 ✔ |
| RF-33 | Crear una tarea de backup desde un contenedor de BD (`mysql`, `mariadb`, `postgres`) volcando con `docker exec` (credenciales del usuario, nunca del entorno del contenedor) y restaurar en el mismo contenedor (§6.3, §11.2). | 3 ✔ |
| RF-34 | **Grupos de contenedores**: crear, renombrar, colorear, reordenar y borrar grupos; asignar contenedores arrastrándolos o con reglas (nombre, compose o patrón), con vista previa; ver la pestaña agrupada por servidor o por grupo. | 2 |
| RF-35 | **Destinos de guardado**: alta, prueba, edición y baja de destinos de volumen (este Mac, disco externo, pendrive, NAS por SMB/NFS) y remotos (SFTP, FTP/FTPS). El tipo de volumen se detecta solo y se puede corregir; cada tipo tiene su icono en el esquema. | 2 |
| RF-36 | Destinos S3-compatibles (Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, MinIO) y WebDAV. | 3 |
| RF-37 | Destinos Google Drive, Dropbox y OneDrive con OAuth 2 (**aplazado**: requiere registrar las apps de OAuth de cada servicio). | Futuro |
| RF-38 | **Cifrado con contraseña por destino** (`age`): activar, cambiar la contraseña, rotar la clave, **clave de recuperación**, hoja de recuperación y recuperación sin Arka con la CLI `age`. | 2 |
| RF-42 | **Git en los servidores** (§6.14, §14.10): detectar repositorios en las rutas del servidor, ver rama, commit, cambios pendientes y el grafo de commits estilo GitKraken; con SSH, `fetch`, `pull`, `checkout` y forzado con confirmación y copia previa; con solo FTP, vista de solo lectura a partir de `.git`. | 2 |
| RF-44 | **Explorador de ficheros del servidor** (§14.12): navegar por SFTP, FTP/FTPS o carpetas locales; subir arrastrando desde el Finder o el Explorador, descargar, crear carpetas, renombrar y eliminar con confirmación; abrir y **editar ficheros de texto** con detección de conflictos y guardado atómico; ver las versiones anteriores de un fichero en las copias y restaurarlas. | 2 |
| RF-45 | **Explorar los datos de un volcado** (§14.13): convertir una versión de BD (MySQL/MariaDB o PostgreSQL) en una **base SQLite temporal** para ver sus tablas como una hoja de datos, filtrar, ordenar y ejecutar SQL de solo lectura, sin tocar ningún servidor. | 2 |
| RF-46 | **Aviso de poco espacio** (§10.9) en los **servidores** (por SSH, SFTP, FTP si el servidor lo informa, o en local) y en los **destinos** (volúmenes, SFTP, FTP, WebDAV, nube y la cuota que fije el usuario en S3), con umbrales configurables, aviso de que **la próxima copia no cabe**, y comprobación antes de restaurar en un servidor. Lo que no se puede medir se muestra como "no disponible" con el motivo. | 2 |
| RF-47 | **Centro de notificaciones** (§10.10, §14.14): una vista que guarda todo lo que necesita atención (copias y restauraciones fallidas, servidores caídos, destinos desconectados o con error, copias pendientes demasiado tiempo, poco espacio, versiones corruptas, huellas cambiadas, contenedores con problemas), agrupando las repeticiones, marcando lo leído y resolviendo solo cuando el problema desaparece. | 2 |
| RF-43 | **Terminal en el servidor** (§14.11): sesión interactiva por SSH (o shell local para el servidor *Este Mac*) en pestañas dentro de la app, también abierta en la carpeta de un repositorio. | 2 |
| RF-41 | **Recuperar Arka desde las copias** (§16.2): instantánea automática de la configuración en cada destino (cifrada y con las contraseñas de los servidores si el destino está cifrado), asistente de primer arranque "Recuperar desde mis copias" y reconstrucción del registro. | 2 |
| RF-39 | Cada tarea elige un destino **principal** y cero o más **copias**, cada una con su retención. Las copias a destinos desconectados quedan pendientes y se entregan al volver (también al enchufar un pendrive). | 2 |
| RF-40 | Expulsar un volumen de destino desde Arka de forma segura y avisar de los límites de su sistema de ficheros (FAT32 con versiones > 4 GB, solo lectura). | 2 |

### 3.2 No funcionales

| ID | Requisito |
|---|---|
| RNF-01 | **Rendimiento UI**: 60 fps en el esquema con 30 servidores, 60 recursos y 5 ejecuciones activas. |
| RNF-02 | **Memoria**: volcado, descarga y compresión en *streaming*; RSS < 150 MB con una BD de 50 GB. |
| RNF-03 | **Aislamiento**: el *panic* de una ejecución queda capturado y la marca como `Failed`; el proceso sigue vivo. |
| RNF-04 | **Integridad**: SHA-256 de cada versión; las escrituras son atómicas en todos los destinos (`.partial` y *rename*, o el mecanismo equivalente de cada destino, ADR-011) y no puede existir una versión a medias con nombre definitivo. |
| RNF-05 | **Arranque**: ventana visible en < 1,5 s; el proceso en segundo plano consume < 1 % de CPU en reposo. |
| RNF-06 | **Plataforma**: macOS 13+ (Apple Silicon e Intel), Windows 10/11 (x64, instalador NSIS por usuario) y Linux x64 (AppImage y .deb, compilados en Ubuntu 22.04). El código específico de cada sistema va tras `cfg` en los adaptadores (secretos, espacio libre, rutas, información del equipo, anti-reposo, bandeja) y la UI adapta los textos (todos los espacios de i18n: «este equipo», el almacén de contraseñas, el gestor de ficheros, los atajos y las rutas de ejemplo de cada sistema) y la barra de título (`ui/src/lib/platform.ts`). El destino por defecto se llama *Este Mac* en macOS y *Este equipo* en Windows y Linux, salvo que el usuario le haya puesto otro nombre; este documento lo llama siempre *Este Mac*. |
| RNF-07 | **Accesibilidad**: `prefers-reduced-motion`, contraste AA y navegación completa por teclado. |
| RNF-08 | **i18n**: UI en español por defecto e inglés preparado; código en inglés. |
| RNF-09 | **Calidad**: `clippy -D warnings` y cobertura del dominio y la aplicación ≥ 80 %. |

---

## 4. Decisiones de arquitectura (ADR)

Formato corto: *contexto → decisión → consecuencias*. Los ADR completos se guardan en `docs/adr/NNNN-titulo.md`.

### ADR-001 · Shell de escritorio: **Tauri 2** + frontend web

- **Contexto**: el requisito principal de la UI es un esquema animado (nodos, aristas con flujo, expansión de nodos y transiciones). El ecosistema web (React Flow, Motion, SVG/Canvas) está muy por delante de las alternativas nativas en Rust (egui, Iced, Slint) en este tipo de visualización.
- **Decisión**: Tauri 2, con backend 100 % Rust y presentación en una SPA web dentro del WebView del sistema (WKWebView en macOS).
- **Consecuencias**: binario pequeño, animaciones de primer nivel e integración con macOS (barra de menús, notificaciones, inicio de sesión). Requiere un contrato IPC tipado (ADR-006).

### ADR-002 · Frontend: **React 19 + TypeScript + Vite**

- `@xyflow/react` (React Flow): el esquema de servidores, con nodos y aristas personalizados.
- `motion` (Motion for React): *springs*, `layout`, `AnimatePresence`, expansión de nodos y *morphs*.
- `elkjs`: layout automático del esquema.
- `@tanstack/react-query`: caché del lado de lectura (las *queries* van a react-query y los *commands* a mutaciones).
- `zustand`: estado efímero (progreso en vivo, selección, nodos expandidos).
- `tailwindcss` v4 + tokens CSS propios; primitivas accesibles de `@radix-ui/*`.
- `cmdk`: paleta de comandos (⌘K).
- `@tanstack/react-virtual`: listas largas del registro.
- `recharts`: gráficos de histórico.

### ADR-003 · Workspace Cargo hexagonal

Crates `domain`, `application` e `infrastructure`, más el binario Tauri como *composition root*. La **regla de dependencias** la impone el compilador: `domain` no depende de nadie, `application` solo de `domain` e `infrastructure` implementa los puertos.

### ADR-004 · Runtime: **tokio**, con trabajo CPU en hilos dedicados

Cada `BackupRun` es una tarea tokio independiente dentro de un `JoinSet`, con su propio `CancellationToken` y su canal de progreso. La compresión, el hashing y el cifrado corren en `spawn_blocking`, en hilos dedicados fuera del reactor. Un *panic* se captura en el `JoinHandle` y se traduce en `RunFailed`. El `RunExecutor` es un puerto, por lo que podría sustituirse por uno basado en subprocesos si algún día hiciera falta aislamiento a nivel de SO.

### ADR-005 · Persistencia de la app: **SQLite** (`sqlx`) + outbox

Configuración, registro y read models en `~/Library/Application Support/Arka/arka.db`. No hay *event sourcing*: se guarda el estado y los eventos se publican mediante un **outbox** en la misma transacción. Es CQRS sin la complejidad de reconstruir agregados.

### ADR-006 · Contrato IPC tipado con **tauri-specta**

Los tipos de comandos, consultas y eventos se generan desde Rust a `ui/src/bindings.ts`. El frontend no escribe a mano ningún tipo que venga del backend.

### ADR-007 · Volcado de BD: **nativo primero, CLI como alternativa**

- **MySQL/MariaDB**: el `NativeMySqlDumper` (sobre `sqlx`/`mysql_async`) genera DDL e `INSERT` multi-fila en *streaming* dentro de `START TRANSACTION WITH CONSISTENT SNAPSHOT`, sin depender de `mysqldump`. Si `mysqldump` está instalado, se puede elegir el `MysqldumpCliDumper` (*Strategy*).
- **PostgreSQL**: `pg_dump` por CLI en formato plano.
- **SQLite**: `VACUUM INTO` y después el volcado `.sql`.
  - **Implementado**: la versión guarda la **copia coherente de la base de datos** (`db/<fichero>.sqlite`), no un volcado `.sql`. Motivos: se restaura byte a byte (tamaño de página, `user_version`, `application_id`, tablas FTS y `WITHOUT ROWID`, secuencias `AUTOINCREMENT`), el explorador de datos (§14.13) la abre tal cual en solo lectura sin convertir nada, ocupa la mitad que guardar las dos cosas y cualquier `sqlite3` la lee sin Arka (`sqlite3 fichero .dump` da el `.sql` si alguien lo quiere). Lo que el `.sql` aportaba al índice (§12.3) se calcula aparte: `db_tables.dump_sha256` es el SHA-256 de las filas de la tabla en su orden de almacenamiento, así que `CompareVersions` sigue detectando las tablas que cambian. Detalle en §11.2.

### ADR-008 · Extracción optimizada por tipo de recurso

> Ampliado por ADR-011: el antiguo repositorio local es ahora un destino más (*Este Mac*), y la versión se construye y se verifica en staging antes de entregarse a los destinos.

- **BD**: se vuelca a `staging/<run_id>/<db>.sql` en el disco local y después se comprime en `staging/<run_id>/`. Volcar a disco primero minimiza la duración de la transacción consistente en el servidor, porque no se frena al ritmo del compresor.
- **Ficheros**: se hace *streaming* directo de cada fichero remoto a una entrada del zip (la descarga async alimenta, mediante un canal acotado, al escritor de zip en `spawn_blocking`). Así no se duplica el espacio en disco con una copia temporal del árbol.
- El zip se construye y se verifica en staging; después la fase `Storing` lo entrega a cada destino con su escritura atómica (ADR-011). Si el principal es un volumen y el staging está en ese mismo volumen, la entrega al principal es un *rename*.
- **Consecuencia**: antes de empezar se comprueba que hay espacio libre suficiente en el staging y en el destino principal, con una estimación a partir del tamaño de la BD o del listado de ficheros.

### ADR-009 · Cada destino se describe a sí mismo

Cada `.zip` lleva su `manifest.json` y, a su lado, un `.sha256`. Si se pierde `arka.db`, el registro de versiones se reconstruye escaneando los destinos (RF-25). SQLite es la caché rápida y los destinos son la verdad física.

### ADR-010 · Monitorización de contenedores Docker por SSH

Completo en [`docs/adr/0010-monitorizacion-de-contenedores.md`](adr/0010-monitorizacion-de-contenedores.md).

- **Contexto**: los servidores ejecutan sus servicios en Docker y queremos ver su estado y su consumo sin instalar nada en ellos.
- **Decisión**: se reutiliza la conexión `russh`. Por SSH se reenvía el socket de Docker (*direct-streamlocal*) y se consulta la API de Docker Engine con `hyper`; si el servidor no lo permite, se usa `docker … --format json` por `exec`. Es de solo lectura, con una lista blanca de endpoints `GET`. Las métricas son telemetría efímera; el inventario y sus transiciones son dominio. La monitorización se **activa por servidor** (`Off` / `OnDemand` / `Always`) y con `Off` no hay conexión.
- **Consecuencias**: nuevo contexto *Containers*, `AccessKind::Docker`, pestaña **Contenedores** y `hyper` como dependencia de `engines`. Acceder al socket de Docker equivale a `root`, y la UI lo advierte.

### ADR-011 · Destinos de guardado múltiples y cifrado por contraseña

Completo en [`docs/adr/0011-destinos-de-guardado-y-cifrado.md`](adr/0011-destinos-de-guardado-y-cifrado.md).

- **Contexto**: todas las copias estaban en un solo Mac; pendrives, discos, NAS, SFTP o la nube no se distinguían; y las copias se guardaban en claro.
- **Decisión**: agregado `Destination` (contexto *Storage*) con tipos de volumen (este Mac, disco externo, pendrive, NAS) y remotos (SFTP, FTP/FTPS, WebDAV, S3-compatibles, Drive, Dropbox y OneDrive). Cada tarea tiene un destino principal y copias. La versión se construye y se verifica en el staging del Mac, y la fase `Storing` la entrega a cada destino de forma atómica a través del puerto `DestinationStore`. Las copias para destinos ausentes quedan pendientes y las entrega el sincronizador desde el principal. Cifrado `age` por destino: una identidad X25519 protegida con contraseña y guardada en el propio destino, de modo que cifrar no necesita la contraseña.
- **Consecuencias**: fase nueva, retención por destino, cuarta columna en el esquema, pantalla Destinos y dependencias `age` y `opendal`. Sustituye a RF-24 y RF-26.

### ADR-013 · Copias incrementales deduplicadas y límite de ancho de banda

Completo en [`docs/adr/0013-copias-incrementales-deduplicadas.md`](adr/0013-copias-incrementales-deduplicadas.md); formato en [`docs/format/arka-dedup-1.md`](format/arka-dedup-1.md).

- **Contexto**: cada versión de ficheros es un zip completo: orígenes grandes que cambian poco se descargan, se guardan y se suben enteros en cada copia, y no hay forma de limitar el tráfico.
- **Decisión**: modo de copia por tarea de ficheros (zip por defecto, o incremental deduplicada). Troceado por contenido (FastCDC 512 KiB/1 MiB/8 MiB, tabla *gear* con clave), ids HMAC-SHA256, zstd por fragmento, paquetes de 32 MiB nombrados por su SHA-256, índice en segmentos y el índice de la versión (§12.3, formato 3) como árbol de la versión, que es el punto de confirmación. Cifrado `age` del destino para todo; una clave de deduplicación por instalación en el llavero (copias sin contraseña). Compactación en segundo plano. Límite de ancho de banda con cubos de fichas por ámbito y franjas. CLI `arka-restore` independiente.
- **Consecuencias**: dos formatos de versión (`VersionReader`), caché local del índice, trabajo de compactación, crates `arka-dedup` y `arka-restore`, ninguna crate externa nueva.

---

## 5. Arquitectura general

### 5.1 Vista de capas

```mermaid
flowchart TB
    subgraph UI["Presentación — ui/ (React + Motion + React Flow)"]
        V[Esquema · Tareas · Registro · Servidores]
        RQ[react-query · lado lectura]
        ZS[zustand · progreso en vivo]
    end

    subgraph TAURI["Composition root — app/ (Tauri 2)"]
        CMD[tauri commands]
        EVT[Event emitter → UI]
        DI[wiring.rs]
        TRAY[Barra de menús · login item · anti-reposo]
    end

    subgraph APP["Aplicación — crates/application"]
        CB[CommandBus]
        QB[QueryBus]
        CH[Command handlers]
        QH[Query handlers]
        PORTS[[Puertos: traits]]
        PROJ[Proyectores]
    end

    subgraph DOM["Dominio — crates/domain"]
        AGG[Server · BackupPlan · BackupRun · BackupVersion · Destination<br/>RetentionEvaluator · NextFireCalculator]
    end

    subgraph INFRA["Infraestructura — crates/infrastructure"]
        REPO[Repos SQLite]
        CONN[Conectores: MySQL · PG · SFTP · FTP · Local]
        LREP[Destinos: volúmenes · SFTP · FTP · nube<br/>Sincronizador · cifrado age]
        ZIP[Archiver zip + sha256]
        SCH[Scheduler]
        EXE[RunExecutor tokio]
        SEC[Llavero macOS]
        BUS[EventBus + Outbox]
    end

    V --> RQ & ZS
    RQ -- invoke --> CMD
    EVT -- emit --> ZS
    CMD --> CB & QB
    CB --> CH --> AGG
    QB --> QH
    CH --> PORTS
    QH --> PORTS
    INFRA -. implementa .-> PORTS
    BUS --> PROJ
    BUS --> EVT
```

### 5.2 Estructura del repositorio de código

```
backups/
├── AGENTS.md · CLAUDE.md · Cargo.toml
├── docs/{SDD.md, adr/, ui/}
├── crates/
│   ├── domain/src/{inventory, tasks, execution, catalog, storage, shared}/
│   ├── application/src/{commands, queries, ports, projections, bus}/
│   ├── platform/src/   # FFI con el sistema (energía, red, despertar, VSS): el único crate con `unsafe` (ADR-012)
│   ├── time/src/       # arka-time: fechas y horas sobre jiff y los formatos RFC 3339 persistidos (issue #71)
│   └── infrastructure/
│       ├── src/{persistence, connectors, repository, destinations, encryption, compression, scheduling, execution, secrets, events, system}/
│       └── migrations/
├── app/src/{main.rs, wiring.rs, ipc/, events.rs, tray.rs, power.rs}
└── ui/src/
    ├── app/              # shell: navegación, rutas, dock de ejecuciones
    ├── features/
    │   ├── schematic/    # PANTALLA PRINCIPAL: esquema servidores → Mac
    │   ├── tasks/        # lista de tareas + asistente
    │   ├── catalog/      # registro de copias y de actividad
    │   ├── servers/
    │   ├── containers/   # pestaña Contenedores: esquema servidor → compose → contenedor
    │   ├── destinations/ # pantalla Destinos y su asistente
    │   ├── restore/
    │   └── settings/
    ├── design-system/    # tokens.css, motion.ts, primitivas
    ├── lib/              # ipc.ts, queryKeys.ts, i18n
    └── bindings.ts       # GENERADO
```

### 5.3 Flujo de un backup (de extremo a extremo)

```mermaid
sequenceDiagram
    autonumber
    participant S as Scheduler
    participant CB as CommandBus
    participant X as RunExecutor
    participant P as Pipeline
    participant SRV as Servidor remoto
    participant ST as Staging (Mac)
    participant D as Destinos (Mac, pendrive, NAS, nube…)
    participant C as Catálogo / Registro
    participant UI
    S->>CB: RunPlan(plan_id, Scheduled)
    CB->>X: submit(run)
    X->>P: execute(run, cancel)
    P-->>UI: run://state Running → la línea se pone en verde y empieza el flujo
    P->>SRV: volcado SQL / lectura de ficheros
    SRV-->>P: stream de datos (partículas hacia el Mac)
    P->>ST: escribe el .zip (compresión)
    P->>ST: verifica (CRC + sha256)
    P->>D: entrega a cada destino disponible (cifra con age si procede) · escritura atómica
    P-->>UI: partículas Mac → destinos
    P->>C: registra BackupVersion con sus copias (Pending si un destino no está)
    P->>D: aplica la retención de cada destino conectado
    P->>C: registra los borrados en la actividad
    P-->>UI: run://state Succeeded → animación de éxito en el nodo
```

---

## 6. Modelo de dominio (DDD)

### 6.1 Contextos delimitados

```mermaid
flowchart LR
    I[Inventory<br/><i>Server, Access, Health</i>]
    T[Tasks<br/><i>BackupPlan, Schedule, RetentionPolicy</i>]
    E[Execution<br/><i>BackupRun, Phases</i>]
    C[Catalog<br/><i>BackupVersion, ActivityLog</i>]
    R[Restore<br/><i>RestoreJob</i>]
    M[Monitoring<br/><i>read models del esquema</i>]
    K[Containers<br/><i>ContainerInventory</i>]
    S[Storage<br/><i>Destination, cifrado</i>]
    I -- ServerId --> T
    I -- ServerId + Access::Docker --> K
    T -- PlanSnapshot --> E
    E -- VersionRecorded --> C
    C -- BackupVersion --> R
    S -- DestinationId --> T & C
    I & T & E & C & K & S -- eventos --> M
```

- Los contextos se referencian **solo por ID**.
- Al lanzarse, `Execution` recibe un **snapshot inmutable** de la tarea (`PlanSnapshot`): editar la tarea no afecta a la ejecución en curso.

### 6.2 Agregado `Server` (contexto *Inventory*)

```rust
pub struct Server {
    id: ServerId,
    name: ServerName,                 // "web-01"
    host: Host,                       // "10.0.0.12" | "web01.example.com" | Localhost
    accesses: Vec<Access>,            // ≥1; como mucho uno por protocolo
    tags: Vec<Tag>,
    health: ServerHealth,
    version: u64,
}

pub enum Access {
    MySql    { port: Port, user: String, secret: SecretRef, tls: TlsMode, tunnel: Option<SshTunnel>,
               certificate: Option<HostKeyFingerprint> },   // certificado TLS fijado (TOFU, §16), sin túnel
    Postgres { port: Port, user: String, secret: SecretRef, tls: TlsMode, tunnel: Option<SshTunnel>,
               certificate: Option<HostKeyFingerprint> },
    Sftp     { port: Port, user: String, auth: SshAuth, host_key: Option<HostKeyFingerprint>,
               jump: Option<SftpJump> },   // bastión ProxyJump con su propio login y huella
    Ftp      { port: Port, user: String, secret: SecretRef, security: FtpSecurity },
    Docker   { transport: DockerTransport, monitoring: MonitoringMode },   // §6.8
    Local { folder: Option<LocalFolder> }, // ficheros/BD de este mismo Mac, con una carpeta opcional
    Mongo    { port: Port, user: String, secret: SecretRef, tls: TlsMode, tunnel: Option<SshTunnel>,
               auth_source: DbName },                                    // §11.7
    Redis    { port: Port, user: Option<String>, secret: Option<SecretRef>,
               copy: RedisCopy },  // Network | SftpCredentials (resuelto a Ssh{..}), §11.7
}

pub enum DockerTransport {
    Ssh   { port: Port, user: String, auth: SshAuth, host_key: Option<HostKeyFingerprint>,
            socket: SocketPath },     // por defecto /var/run/docker.sock
    SftpCredentials { socket: SocketPath },  // "Usar las credenciales SFTP": usuario, secreto y huella del acceso SFTP
    Local { socket: SocketPath },     // Docker de este Mac
}

pub enum MonitoringMode { Off, OnDemand, Always }   // por defecto OnDemand
```

**Invariantes**: al menos un acceso y uno como mucho por protocolo; el nombre es único; un servidor con tareas no se puede borrar (primero hay que borrar o mover sus tareas); `SecretRef` es solo una referencia al llavero.
**Eventos**: `ServerRegistered`, `ServerUpdated`, `AccessAdded`, `AccessRemoved`, `ServerHealthChanged`, `ServerRemoved`, `ContainerMonitoringChanged { from, to }`.
Cambiar el modo de monitorización es un método de negocio del agregado (`server.set_container_monitoring(mode)`): requiere un acceso Docker y queda en la auditoría de configuración.
**Host de un servidor local**: si todos sus accesos son de este equipo (`Local` y Docker con el socket local, `Access::is_on_this_machine`), el host es opcional y uno vacío se guarda como `localhost` (`Host::of_server`, en `RegisterServer` y `UpdateServer`). En cuanto hay un acceso de red (SFTP, FTP, MySQL, PostgreSQL, MongoDB, Redis o Docker por SSH o con las credenciales SFTP), vuelve a ser obligatorio. El asistente de servidores (§14.4) pide el host en su primer paso y ofrece «Es este equipo», que escribe `localhost`.

**Carpeta del acceso Local** (`LocalFolder { path: RemotePath, volume: Option<VolumeRef> }`): opcional. Se escribe o se elige con el diálogo del sistema («Elegir carpeta…»); si está en un volumen extraíble se guarda su `VolumeRef`, como en los orígenes de las tareas (§6.3.1, `LocateVolume`). Es solo un punto de partida: el asistente de tareas abre su explorador en ella (paso *Recurso*, con el acceso Local), el explorador de ficheros empieza en ella (lugar `folder`, si existe ahora; con el volumen desenchufado abre como siempre) y la tarjeta y el detalle del servidor la muestran. Al terminar el asistente de un servidor cuyo único acceso de ficheros es el Local con carpeta, **«Crear una tarea de copia»** (en su último paso y en el aviso de «Servidor añadido») abre el asistente de tareas con una tarea de ficheros de esa carpeta (y su volumen). Se guarda en `accesses_json` (`{"kind":"local","folder":{…}}`; las filas antiguas sin `folder` cargan igual), viaja en la exportación XML como atributos opcionales del `<access kind="local">` (`folder`, `volume-uuid`, `volume-root`, `volume-label`; los ficheros antiguos se importan sin carpeta) y, por tanto, en la instantánea de recuperación (§16.2). `GetServer` la devuelve en `AccessDetailDto.folder`.

**Usuario y contraseña compartidos** («Usar el usuario y la contraseña de SFTP»): un acceso MySQL, PostgreSQL, MongoDB, Redis o FTP puede entrar con el usuario y la contraseña de otro acceso del mismo servidor que los presta (`AccessKind::can_lend_login`: SFTP con contraseña o, si no, FTP), generalizando lo que ya hacían el túnel, Docker y Redis con `SftpCredentials`. La **referencia es el propio `SecretRef`**: el acceso apunta al mismo elemento del llavero que el que presta (`Access::sharing_login_of`), así que hay un solo elemento y cambiar la contraseña de SFTP la cambia para los dos; el usuario se copia y el agregado lo mantiene al día (`update_access` del que presta lo propaga). `Server::login_source(kind)` dice de quién lo toma (el primero, SFTP y después FTP, con el mismo `SecretRef`) y `login_borrowers(kind)` quién depende de él. **Invariantes**: el que presta no se puede quitar ni quedarse sin contraseña (pasar SFTP a clave) mientras otro la use (`AccessRequiredBy`); pedírsela a un acceso que no presta (`Local`, Docker, una clave SSH) es `LoginNotShareable`. En la IPC es `loginFrom: 'sftp' | 'ftp'` en `AccessInput` (sin contraseña propia; `RegisterServer`, `AddAccess` y `UpdateServer` aplican `share_login`) y en `AccessDetailDto`. Dejar de compartir exige una contraseña propia (nunca se escribe en el elemento del que presta) y empezar a compartir olvida la propia; quitar un acceso que compartía no borra el elemento del que presta. En el XML es el atributo `credentials="sftp"` del `<access>` (sin `<secret>` de contraseña), así que también lo conserva la instantánea de recuperación (§16.2); los ficheros antiguos se importan igual. «Probar acceso» usa las credenciales guardadas, es decir, las compartidas, y el editor lo dice. En el editor, el interruptor está activado por defecto al añadir el acceso si hay a quién pedírselas.

Con `SftpCredentials`, el acceso SFTP no se puede quitar mientras Docker dependa de él (`AccessRequiredBy`), y `server.effective_access(Docker)` resuelve el login SSH real (el del SFTP) para probar el acceso, confirmar su huella (`TrustHostKey` la guarda en el acceso SFTP) y monitorizar. Cambiar el host del servidor olvida la huella del login propio de Docker. `SocketPath` exige una ruta absoluta sin `..` ni caracteres de control.

**Túnel SSH de una BD** (`SshTunnel`, en `Access::MySql/Postgres/Mongo { tunnel }`):

```rust
pub struct SshTunnel { host: TunnelHost, login: TunnelLogin, db_host: Option<Host> }
pub enum TunnelHost { SameServer, Bastion(Host) }               // por defecto en la UI: SameServer
pub enum TunnelLogin { Own(SshLogin { port, user, auth, host_key }), SftpCredentials }
```

- **Dónde entra SSH**: en el **propio servidor** (lo habitual: la BD solo escucha en su `localhost`) o en **otra máquina** (bastión). **Con qué login**: uno propio o el del acceso SFTP del servidor (`SftpCredentials`, solo con `SameServer`; como Docker). **Dónde está la BD vista desde allí** (`db_host`): por defecto `127.0.0.1` a través del propio servidor y el host del servidor a través de un bastión.
- `server.effective_access(MySql | Postgres | Mongo)` resuelve el túnel (`SshTunnel::resolve`): el host del servidor como host SSH, el login y la huella del SFTP, y el `db_host` explícito. Los adaptadores solo ven esa forma (`SshTunnel::endpoint`).
- **Invariantes**: un bastión no puede usar las credenciales SFTP; un túnel con `SftpCredentials` exige el acceso SFTP, que no se puede quitar mientras dependa de él (`AccessRequiredBy { by: mysql | postgres | mongo }`); cambiar el host del servidor olvida la huella del login propio de un túnel `SameServer` (no la de un bastión). `TrustHostKey` de un túnel con `SftpCredentials` guarda la huella en el acceso SFTP.
- **Compatibilidad**: los túneles guardados antes (`host`, `port`, `user`, `auth`, `host_key` en `accesses_json`) se leen como un bastión con login propio y la BD en el host del servidor; los campos nuevos (`same_server`, `sftp_credentials`, `db_host`) tienen valor por defecto. En el XML (§9.5) son atributos opcionales de `<tunnel>` (`via`, `credentials`, `db-host`), así que un fichero de la versión 1 escrito antes se sigue importando igual.

**Bastión del acceso SFTP** (`SftpJump`, en `Access::Sftp { jump }`, RF-55, §16): un acceso SFTP puede llegar al servidor a través de un bastión (`ProxyJump`). Es siempre un bastión con **login propio** (host, puerto, usuario y clave o contraseña) y su **propia huella TOFU**; nunca es el propio servidor ni usa las credenciales SFTP. Por dentro reutiliza `SshTunnel` (mismo motor SSH y mismo TOFU que los túneles de BD): `SftpJump::new`/`from_tunnel` validan esa forma, y el conector abre el túnel y hace el handshake SFTP **extremo a extremo** con el servidor, de modo que la huella del destino se sigue comprobando aparte. Una copia exige **las dos huellas confirmadas**: el bastión (si no, `HostKeyUnknown` del bastión) y el servidor SFTP. `TestAccess` las enseña por separado: primero la del bastión (`subject: bastion`, `jump: true`) y, tras `TrustHostKey { jump: true }`, la del servidor. En `accesses_json` es un campo opcional `jump` con la forma de `TunnelJson` (los registros antiguos cargan sin bastión); en el XML (§9.5) es el `<tunnel via="bastion">` opcional dentro del `<access kind="sftp">` con sus secretos `jump-*`, así que también viaja en la instantánea de recuperación (§16.2). La importación de `~/.ssh/config` (§14.4) resuelve el `ProxyJump` contra el propio fichero (host, puerto, usuario y `IdentityFile` del bastión) y lo lleva al acceso; solo el primer salto. Todo lo que entra por SSH con el login del acceso SFTP pasa por el bastión: la terminal (§14.11), git y los comandos remotos (§6.14, scripts §10.12, `df` §10.9), SQLite por SFTP y la salud periódica, que sondea el **bastión** (con su huella sin confirmar es `Degraded`). Docker, Redis y los túneles de BD **no** pueden tomar prestado (`SftpCredentials`) un login SFTP que va por bastión (`InvalidValue { field: "jump" }`): se conectan directamente al host y llegarían a otra máquina, o a ninguna; un acceso guardado así antes no se resuelve (`effective_access` → `None`) en vez de conectar directamente. Los destinos SFTP tampoco tienen bastión (el asistente no ofrece copiar el acceso de un servidor que lo usa).

**Detalle de lo implementado**: `AccessKind::Mongo` y `AccessKind::Redis` (al final de la lista). Redis con `RedisCopy::SftpCredentials` exige el acceso SFTP (`AccessRequiredBy { by: "redis" }` al quitarlo) y `effective_access(Redis)` lo resuelve a `RedisCopy::Ssh { port, user, auth, host_key }`, como Docker. Los dos son accesos de BD (`supports_databases`).

### 6.3 Agregado `BackupPlan` = Tarea de backup (contexto *Tasks*)

```rust
pub struct BackupPlan {
    id: PlanId,
    name: PlanName,                   // "shop (MySQL)"
    server: ServerId,
    source: Source,                   // UN recurso por tarea → UNA línea en el esquema
    schedule: Schedule,               // Manual | Cron(CronExpr) | Interval(Duration)
    retention: RetentionPolicy,       // ver §7 (la de la tarea; cada destino puede tener la suya)
    targets: NonEmpty<PlanTarget>,    // destinos: exactamente un Primary y 0..n Copy (§6.11)
    options: BackupOptions,           // compresión, nivel, cifrado, reintentos, timeouts, nombre
    enabled: bool,
    version: u64,
}

pub enum Source {
    Database { access: AccessKind, database: DbName, selection: TableSelection,
               container: Option<DbContainer> },   // RF-33: una BD dentro de un contenedor (access = Docker)
    Files    { access: AccessKind, root: RemotePath, include: Vec<Glob>, exclude: Vec<Glob>,
               follow_symlinks: bool, preserve_metadata: bool },
}

pub struct PlanTarget {
    destination: DestinationId,
    role: TargetRole,                    // Primary | Copy
    retention: Option<RetentionPolicy>,  // None = la de la tarea (§7.4)
}
```

**BD en un contenedor** (RF-33, fase 3): `DbContainer { name: ContainerName, engine: MySql | Postgres, user: Username, secret: SecretRef }`. El acceso del recurso es el **Docker** del servidor (con su login SSH o el de SFTP) y el volcado corre dentro del contenedor con `docker exec` (§11.2). La contraseña la da el usuario (`SetContainerDbCredentials`, al llavero en `arka/<servidor>/container-db/<contenedor>`); Arka **nunca lee el entorno** del contenedor. El motor se propone a partir de la imagen (`mysql`, `mariadb`, `percona` → MySQL; `postgres` → PostgreSQL). Se restaura en el **mismo contenedor** (la ejecución que produjo la versión lo nombra), completa (no por tablas).

**Invariantes**: el `access` del recurso debe existir en el servidor (se valida en el handler con el puerto de Inventory); una BD requiere un acceso de BD y unos ficheros requieren SFTP, FTP o Local; una `CronExpr` no puede dispararse con menos de 5 minutos de separación; el nombre de la tarea es único por servidor; la carpeta destino dentro del repositorio se deriva de forma determinista (`<server-slug>/<db|files>-<recurso-slug>/`) y no cambia aunque se renombre la tarea; la tarea tiene **exactamente un destino `Primary`**, sin destinos repetidos, y todos deben existir (se valida en el handler con el puerto de Storage).
**Eventos**: `PlanCreated`, `PlanUpdated`, `PlanEnabled`, `PlanDisabled`, `PlanDeleted`, `RetentionChanged`, `TargetsChanged`.

**Detalle de lo implementado**: `Source::Files.docker_volume: Option<DockerVolumeSource { name: DockerVolumeName, pause_containers }>` con acceso `Docker` (§11.7, RF-58); un origen de ficheros con acceso `Docker` exige el volumen y viceversa. Un origen de BD con acceso `Redis` exige `TableSelection` completa (el RDB es siempre entero).

#### 6.3.1 Orígenes en volúmenes extraíbles

Un recurso de ficheros con acceso `Local` puede estar en un **volumen extraíble** (pendrive, disco externo, tarjeta SD) o en un recurso de red montado:

```rust
pub enum Source {
    Files { access: AccessKind, root: RemotePath, volume: Option<VolumeRef>, /* … */ },
    // …
}
pub struct VolumeRef { uuid: VolumeUuid, relative_root: RelativePath, label: String } // label: solo para mostrarlo
pub enum Schedule { Manual, Cron(CronExpr), Interval(Duration), WhenConnected { min_interval: Duration } }
```

- **Identificación**: al elegir una carpeta en el asistente, si está dentro de un volumen que no es el del sistema, Arka guarda su UUID (DiskArbitration en macOS; en Windows el GUID del volumen, `\\?\Volume{…}\`; en Linux el UUID de `/dev/disk/by-uuid`) y la ruta **relativa** a su raíz. En cada ejecución resuelve el punto de montaje actual, así que da igual que el pendrive aparezca como `/Volumes/FOTOS`, `/Volumes/FOTOS 1` o `E:\`. Lo hace el mismo `VolumeWatcher` de los destinos (§11.1).
- **Volumen ausente**: si al empezar (`Preparing`) el volumen no está montado, la ejecución termina **`Skipped { reason: SourceVolumeAbsent }`**: no es un fallo, no se reintenta, no abre una alerta (§10.10), no ejecuta la retención y no cambia la última copia correcta. Si se desconecta **a mitad**, la ejecución falla de forma limpia (como hoy cualquier error de lectura que no es de un fichero concreto) y se reintenta al volver a conectarlo.
- **«Al conectarlo»** (`Schedule::WhenConnected`): el planificador escucha `VolumeEvent::Mounted` y lanza la tarea si su volumen es el que se ha montado y ha pasado `min_interval` desde su última copia correcta (por defecto **12 h**: enchufarlo y desenchufarlo varias veces en un rato no copia cada vez). Una espera de 10 s después de montarse deja que el sistema termine de montarlo. También acepta "Copiar ahora". Las tareas con cron o intervalo y origen extraíble simplemente se saltan si no está.
- **Al terminar**: la notificación "Copia de *Pendrive fotos* terminada · ya puedes expulsarlo" (con el botón **Expulsar**, `VolumeWatcher::eject`) solo para las tareas «Al conectarlo». Arka **nunca escribe** en un volumen de origen; solo lo lee.
- **En el esquema**: el recurso muestra el icono `usb` o `hard-drive` y su línea pasa a *Sin conexión* con "Pendrive no conectado · última copia hace 3 días"; con «Al conectarlo», la insignia dice "Se copiará al conectarlo". Al enchufarlo, la línea vuelve a su estado con `stateCrossfade` y, si toca copia, empiezan las partículas.
- **Invariantes**: `WhenConnected` exige un origen con `volume`; un volumen de origen no puede ser a la vez la raíz de un destino de la misma tarea (copiaría el destino dentro de sí mismo).
- **Implementado**: `Source::Files.volume: Option<VolumeRef>` (solo con acceso `Local`), `Schedule::WhenConnected { min_interval }` (≥ 5 min, 12 h por defecto; `is_scheduled` es `false`: no dispara por tiempo), `SkipReason::SourceVolumeAbsent` (el pipeline lo decide **antes** de empezar). La consulta `LocateVolume(path)` dice si una carpeta está en un volumen extraíble; la notificación lleva el destino `EjectSource(plan)` y el comando `EjectVolume` expulsa el volumen. La exportación XML (§9.5) lleva el volumen del origen (`<volume uuid root label>` dentro de `<source>`) y «Al conectarlo» como `kind="manual"` con un hijo `<when-connected min-interval-secs>`, así que un Arka anterior la importa como manual.
- **Origen y destino en volúmenes distintos** (USB → USB, disco → pendrive) es simplemente un origen extraíble con un destino de volumen (§6.11): cada uno con su estado y sus avisos.


#### 6.3.2 Ficheros `.arkaignore` en el origen

> Responde a: *quiero que lo que no hay que copiar se decida junto a los propios ficheros, como con Git, y no solo en la tarea.*

- **Qué es**: un fichero de texto `.arkaignore` en **cualquier carpeta** del origen de una tarea de ficheros (SFTP, FTP/FTPS, local, volúmenes extraíbles y, desde la fase 3, volúmenes Docker). Sigue la **sintaxis de `.gitignore`**: una regla por línea, `#` para comentarios, `*`, `?`, `[…]` y `**`, `/` al final para "solo carpetas", `/` al principio para anclar a la carpeta del fichero, `!` para volver a incluir, y `\` para escapar. Cada `.arkaignore` se aplica a su carpeta y a todo lo que hay debajo; uno más profundo puede matizar a los de arriba (como en Git, una carpeta excluida no se recorre, así que un `!` no puede rescatar nada de dentro de ella).
- **Cómo se combina con la tarea** (`Source::Files.include`/`exclude`, §6.3): un fichero se copia si cumple los *globs* de inclusión de la tarea, **no** cumple sus exclusiones **y** no lo excluye ningún `.arkaignore`. Un `!` de un `.arkaignore` nunca deshace una exclusión de la tarea: la tarea manda.
- **Opciones de la tarea** (`FileSelectionOptions`, en `Source::Files`): `respect_arkaignore: bool` (activado por defecto) y `respect_gitignore: bool` (desactivado por defecto: tratar también los `.gitignore` del origen como si fueran `.arkaignore`, útil para no copiar `node_modules/` ni artefactos de compilación de un proyecto). El propio `.arkaignore` **se copia** (así una restauración lo recupera), salvo que una regla lo excluya.
- **Dónde se aplica**: el servicio de dominio puro `IgnoreRules` (análisis y evaluación de las reglas, con `globset`) se usa al **listar** (`FileSource::list`): al entrar en una carpeta, el listado lee primero su `.arkaignore` (como mucho 256 KB y 10 000 reglas; uno mayor, ilegible o con una regla inválida deja un aviso con la línea y se ignora esa regla, nunca hace fallar la copia) y **no desciende** a las carpetas excluidas, así que excluir `node_modules/` también ahorra el tiempo de recorrerlo. Lo usan igual la ejecución, `PreviewFileSelection`, la estimación de `Preparing`, la prueba de restauración (§10.11) y el cálculo de espacio.
- **Trazabilidad**: el índice de la versión (§12.3) guarda en una tabla `ignore_files(path, sha256, rules)` los `.arkaignore` (y `.gitignore`) que se aplicaron, y en `backup` el número de ficheros y bytes excluidos por ellos (`ignored_files`, `ignored_bytes`); el informe de la versión lo muestra ("1 240 ficheros (3,4 GB) excluidos por 3 `.arkaignore`"). Las rutas excluidas no se guardan una a una.
- **Vista previa** (`PreviewFileSelection`, §9.3): además de lo que entra, lista los `.arkaignore` encontrados y, para cada carpeta o fichero excluido de los primeros niveles, **la regla que lo excluye** ("`/var/www/.arkaignore:3` · `cache/`"), como `git check-ignore -v`.
- **Crear y editar** (comando `WriteIgnoreFile(server, access, dir, content, expect)` → reutiliza `RemoteFs::write_atomic` con la precondición de conflictos de §14.12, y queda en la actividad, categoría `files`):
  - En el paso *Recurso* del asistente de tareas, el botón **"Crear .arkaignore aquí"** (o "Editar", si ya existe) en la raíz o en cualquier carpeta del explorador remoto, que abre el editor con **plantillas** que se pueden combinar: *Web / PHP* (`vendor/`, `cache/`, `*.log`, `storage/framework/`), *Node* (`node_modules/`, `.next/`, `dist/`), *Python* (`__pycache__/`, `.venv/`, `*.pyc`), *Sistema* (`.DS_Store`, `Thumbs.db`, `desktop.ini`, `$RECYCLE.BIN/`), *Temporales* (`*.tmp`, `*.swp`, `~*`) y *Git* (`.git/`). La vista previa de la selección se recalcula al guardar.
  - En el explorador de ficheros (§14.12): "Nuevo .arkaignore" en el menú de una carpeta, y el editor de texto reconoce `.arkaignore` con resaltado propio y comprobación de las reglas en vivo (las inválidas subrayadas).
  - El editor avisa si una regla excluiría **todo** el origen (`*` o `/`) o la carpeta raíz de la tarea.
  - En un **volumen extraíble de origen** (§6.3.1), escribir el `.arkaignore` es la única excepción a "Arka nunca escribe en un volumen de origen", y solo por una acción explícita del usuario en el editor, nunca durante una copia.
- **Restaurar**: los `.arkaignore` se restauran como cualquier fichero. Restaurar **no** borra en el destino lo que un `.arkaignore` excluía de la copia: no está en la versión y no se toca.
- **Pruebas**: `IgnoreRules` contra una batería de casos de la especificación de `.gitignore` y, en una prueba de integración, contra `git check-ignore` sobre el mismo árbol (mismo resultado); la combinación con los *globs* de la tarea (un `!` no deshace una exclusión de la tarea); carpetas excluidas que no se recorren; `.arkaignore` demasiado grande o con reglas inválidas (aviso, la copia sigue); los tres conectores (local, SFTP, FTP) con la misma batería; el índice y el informe; y un e2e del asistente que crea un `.arkaignore` con una plantilla y ve cambiar la vista previa.
- **Implementado**:
  - **Dominio** (`domain::tasks::ignore`): `FileSelectionOptions` (`Source::Files.selection`; por defecto `.arkaignore` sí y `.gitignore` no; las tareas guardadas antes —sin los campos en `source_json`— y los XML de configuración sin los atributos `respect-arkaignore`/`respect-gitignore` toman esos valores), `IgnoreRules` (análisis línea a línea con su problema, y la última regla que coincide), `IgnoreTree` (los ficheros por carpeta: el más profundo primero; `decide` para el recorrido y `is_path_ignored` como `git check-ignore`). Las reglas se traducen a *globs* de `globset` (`{`, `}` y `,` son literales; `x/**` no coincide con `x`; `***` y `a**b` son `*`). En una misma carpeta se leen `.gitignore` y luego `.arkaignore` (este gana). `/` o `!` solos son **reglas vacías** (como en Git no excluyen nada) y se avisan como inválidas.
  - **Recorrido**: los motores (`engines`, que no conocen el dominio) reciben un `IgnoreHook` (`list_ignoring` en local, SFTP y FTP): leen los ficheros de exclusión de cada carpeta **antes** de sus entradas (sin leer uno cuyo tamaño listado supera 256 KB), preguntan por cada entrada que **los *globs* de la tarea dejan pasar** y no descienden a una carpeta excluida. La infraestructura implementa el *hook* con el `IgnoreTracker` (aplicación, puro), que cuenta y explica. El puerto `FileSource::list` devuelve `FileListing { entries, ignore: IgnoreReport }` (ficheros encontrados con su SHA-256 y sus reglas, ficheros/bytes/carpetas excluidos, las entradas excluidas de los **3 primeros niveles** —200 como mucho— con su regla, y los avisos). Los listados que no son una copia (destino de una restauración, espejo de `.git`) usan `FileSelectionOptions::none()`.
  - **Recuentos**: `ignored_files`/`ignored_bytes` cuentan los ficheros que la tarea habría copiado y un fichero de exclusión excluyó; una carpeta excluida cuenta **una vez** en `ignored_dirs` (desviación: no se recorre, así que sus ficheros no se cuentan). El informe lo dice: "4 ficheros (12 KB) y 2 carpetas excluidos por 3 ficheros de exclusión".
  - **Avisos** de la versión: `IgnoreRuleInvalid` (regla inválida, más de 10 000 reglas o un fichero que no es UTF-8) e `IgnoreFileSkipped` (demasiado grande o ilegible), con la ruta del fichero y la línea; cuentan como avisos de la versión ("con avisos"), nunca la hacen fallar. El log de la ejecución nombra los ficheros aplicados y lo excluido.
  - **Índice** (formato 2): `ignore_files(path, sha256, rules)` con `rules` = las reglas aplicadas, una por línea, y `backup.ignored_files`/`ignored_bytes`/`ignored_dirs`. Un índice de formato 1 se sigue leyendo (sin exclusiones). `GetVersionReport` devuelve `ignore` (ficheros, reglas y recuentos) y `ExportVersionReport` añade la sección *Exclusiones*.
  - **`PreviewFileSelection`** acepta `respectArkaignore`/`respectGitignore` y devuelve `ignoreFiles` (ruta, carpeta y nº de reglas), `ignoredFiles`/`ignoredBytes`/`ignoredDirs`, `ignored` (`path`, `file:line`, `pattern`) e `ignoreWarnings`. El total ("de N ficheros en la carpeta") no aplica exclusiones.
  - **`WriteIgnoreFile(serverId, access?, dir, content, expected?, force)`** (contexto *files*, no transaccional) escribe `<dir>/.arkaignore` en UTF-8 con `\n` y salto final, con `RemoteFs::write_atomic` y la precondición de `SaveTextFile` (`NotExists` si es nuevo, `Unchanged` con el sello leído); devuelve `Saved{stamp}` o `Conflict{current}`; ≤ 256 KB. Actividad `files.ignoreWritten` ("Guardado en web-01: /var/www/.arkaignore (8 reglas)"), sin el contenido. Leer uno es `OpenTextFile` (`NotFound` = no existe).
  - **UI**: en el paso *Recurso*, el botón del explorador remoto (y el propio `.arkaignore` de la lista) abre el editor (`IgnoreEditorDialog`, compartido con el explorador): plantillas que se suman (cada una añade solo las reglas que faltan, bajo un comentario con su nombre), CodeMirror con el lenguaje `arkaignore` (resaltado propio y las líneas inválidas subrayadas en rojo, las que excluyen todo en ámbar) y la lista de problemas con su línea; avisa si la carpeta está fuera de la raíz de la tarea (no se aplicaría) y si una regla excluye todo. Los interruptores "Usar los .arkaignore del origen" y "Usar también los .gitignore" están junto a los demás del origen (no en *Opciones*), porque cambian la vista previa, que muestra lo excluido, los ficheros (cada uno editable) y "Por qué se excluye" (`.arkaignore:2 · vendor/`). En el explorador de ficheros, "Nuevo .arkaignore" en el menú de una carpeta y en la barra (o "Editar .arkaignore" si ya existe); el editor de un `.arkaignore` o `.gitignore` muestra las mismas comprobaciones. La lógica de la UI (`ui/src/lib/ignore.ts`) replica la del dominio.
  - **Limitaciones**: un servidor FTP que no muestra los ficheros ocultos en sus listados (`LIST` sin `-a`) no deja ver sus `.arkaignore`; los volúmenes Docker (fase 3) los aplicarán cuando lleguen. Los filtros de una tarea con origen en un volumen Docker todavía no se editan (su paso *Recurso* sigue siendo de solo lectura).
  - **Editar una tarea existente**: en el asistente de edición, el paso *Recurso* de una tarea de ficheros (SFTP, FTP o este equipo) muestra la carpeta **fija** (es el recurso: sus versiones son de ella; para copiar otra, se duplica la tarea) y deja cambiar los *globs* de inclusión y exclusión y los interruptores de `.arkaignore` y `.gitignore`, con la misma vista previa en vivo (`PreviewFileSelection`) y el explorador para crear o editar los `.arkaignore`. Se guarda con `UpdatePlan { source }` (la UI manda el origen guardado entero con solo la selección cambiada, así que el volumen extraíble y las demás opciones no se pierden); el agregado valida los *globs* y rechaza cualquier cambio de la identidad del recurso (`ResourceIdentityChanged`), y `UpdatePlan` vuelve a comprobar los destinos de la tarea contra el origen nuevo (`check_targets`): cambiar el volumen de origen al de un destino se rechaza (`SourceVolumeIsDestination`), y si algo cambió emite `PlanUpdated`, que queda en la auditoría de configuración ("Tarea editada"). Las ejecuciones en curso siguen con su `PlanSnapshot`; la siguiente usa la selección nueva.

#### 6.3.3 Modo de copia: zip o incremental deduplicada

> Responde a: *¿por qué cada copia de esta carpeta de 200 GB descarga y guarda 200 GB si solo cambian unos MB?* ([ADR-013](adr/0013-copias-incrementales-deduplicadas.md))

```rust
pub enum VersionFormat { Zip, Dedup }          // shared: también lo usa Catalog

pub struct BackupOptions {
    // … lo de hoy (compresión, nivel, tiempos, reintentos, scripts, condiciones)
    format: VersionFormat,                     // por defecto Zip
    full_read_every: Option<Days>,             // solo Dedup: lectura completa periódica; por defecto 30 días, None = nunca
}
```

- **Invariante**: `format = Dedup` exige `Source::Files` (`DomainError::FormatNotSupportedBySource`); `full_read_every` solo con `Dedup` (1–365 días). La compresión y el nivel del zip no se usan con `Dedup` (zstd nivel 3 por fragmento, fijo en el formato).
- **Cambiar el modo** (`UpdatePlan`) emite `PlanFormatChanged { from, to }` (auditoría de configuración) y solo afecta a las versiones **siguientes**: las anteriores conservan su formato y siguen siendo válidas; la retención cuenta las dos clases juntas.
- **Destinos**: `check_targets` rechaza como destino de una tarea `Dedup` un destino cuyo tipo no admite repositorios deduplicados (hoy todos los admiten: volúmenes, SFTP, FTP/FTPS, S3 y WebDAV; los OAuth de la fase 4 se decidirán al llegar).
- **Las BD siguen en zip**: el volcado ya se comprime mucho y la restauración y el explorador de datos leen el `.sql` de un zip. Su deduplicación (útil para volcados grandes que cambian poco) queda para más adelante (ADR-013), tras medir con volcados reales; solo requerirá permitir `Dedup` con `Source::Database` gracias a `VersionReader` (§11.1).
- **Qué cambia en cada función**: la tabla del punto 1 del ADR-013. En resumen: la ejecución (§10.15), el formato en el destino (§12.4), la retención y la compactación (§7.5), las copias entre destinos (§10.6, §6.11.2), la verificación (§10.8), la restauración (§10.7) y la recuperación sin Arka (§16.4).
- **En el asistente** (§14.4), el paso *Opciones* de una tarea de ficheros ofrece el modo, recomendando el incremental cuando el origen supera 5 GB o 10 000 ficheros.

**Detalle de lo implementado (dominio, ADR-013)**: el modelo sobre el que se construyen la ejecución (§10.15) y la interfaz (§14.4, issue #39).

- **Value objects** (`shared`): `VersionFormat` (`zip` | `dedup`), `ChunkId` y `PackId` (32 bytes) y `DedupKeyId` (8 bytes), con su forma hexadecimal en minúsculas; `DedupRepoId` (UUID, el `repo_id` de `repo.json`); `RateLimit` (≥ 64 KB/s), `DaySet`, `BandwidthWindow` (`from ≠ to`; la parte tras la medianoche pertenece al día en que empieza), `BandwidthPolicy` (≤ 16 franjas; `limits_at`, `is_unlimited`) y `BandwidthLimits::strictest`. En *Tasks*, `FullReadInterval` (1–365 días, 30 por defecto); en *Inventory*, `ServerBandwidth { policy, apply_to_databases }`; en *Catalog*, `DedupStats` (lo nuevo y lo reutilizado no superan lo lógico; los fragmentos nuevos no superan los de la versión).
- **`BackupOptions::with_format(format, full_read_every)`**: `full_read_every` solo con `Dedup`. El invariante del modo frente al origen es de la tarea (`check_format`, en `create` y `change_options`). Cambiar el modo emite `PlanFormatChanged`; crear una tarea ya incremental **no** lo emite (`PlanCreated` basta).
- **`BackupVersion`**: `NewVersion.dedup: Option<DedupStats>`; el formato es `Dedup` exactamente cuando hay estadísticas, y entonces `original_size` y `stored_size` se toman de ellas (`logical_bytes`, `new_stored_bytes`). `VersionRecorded` lleva `format` y `dedup`.
- **Eventos de los repositorios**: los emite el agregado `Destination` (`dedup_repository_initialized`, `dedup_repository_pruned` —nada si no borró ni rehízo nada—, `dedup_repository_damaged` —paquetes ordenados y sin repetir; nada si no hay—) y `set_bandwidth` (`DestinationBandwidthChanged`); `Server::set_bandwidth` emite `ServerBandwidthChanged`. Una política sin ningún límite equivale a ninguna. `DedupRepositoryDamaged` no abre una alerta propia: la abren las copias que pasan a `Corrupt`.
- **Servicios puros** (`services`): `ChangeDetector::decide` (con el motivo de cada lectura: `New`, `NotStored`, `OtherEpoch`, `LostChunks`, `FullRead`, `CoarseTimestamps`, `NoMtime`, `Racy`, `SizeChanged`, `MtimeChanged`, `IdentityChanged`); `SharedSpace` (rasgo) y `RepositorySpace` (implementación con recuentos de referencias por árbol; el reparto de lo atribuido es exacto: el resto de la división va byte a byte a las primeras tareas por id, así que las tareas suman exactamente el físico menos la basura); `PrunePlanner::plan` (paquetes muertos, a rehacer y huérfanos; los fragmentos que hay que copiar —una vez, y solo si no los guarda un paquete que se queda—; los fragmentos vivos que ningún paquete indexado guarda se informan como perdidos y un paquete sin segmento que los contenga no se borra).
- Ninguno de estos valores lleva `serde`: su JSON está en la infraestructura (§13).

### 6.4 Agregado `BackupRun` (contexto *Execution*)

```mermaid
stateDiagram-v2
    [*] --> Queued
    Queued --> Running: start()
    Queued --> Skipped: ya hay una en curso
    Queued --> Cancelled: cancel()
    Running --> Running: advance(phase)
    Running --> Retrying: fail_transient(err)
    Retrying --> Running: retry()
    Retrying --> Failed: retries_exhausted
    Running --> Succeeded: verified + stored(primary) + cataloged
    Running --> Failed: fail(err)
    Running --> Cancelling: cancel()
    Retrying --> Cancelling: cancel()
    Cancelling --> Cancelled: cleanup_done()
    Succeeded --> [*]
    Failed --> [*]
    Cancelled --> [*]
    Skipped --> [*]
```

```rust
pub struct BackupRun {
    id: RunId,
    plan: PlanSnapshot,
    trigger: RunTrigger,              // Manual | Scheduled{fire_time} | Retry{of}
    state: RunState,
    phases: Vec<PhaseRecord>,         // fase, inicio, fin, bytes, items, resultado
    attempt: u8,
    produced: Option<VersionId>,
    error: Option<RunError>,          // Transient | Permanent | Cancelled
}
```

**Eventos**: `RunQueued`, `RunStarted`, `RunPhaseStarted`, `RunPhaseCompleted`, `RunRetrying`, `RunSucceeded`, `RunFailed`, `RunCancelled`, `RunSkipped`.
`RunProgressed` **no** es un evento de dominio: es telemetría efímera (§10.4).

### 6.5 Agregado `BackupVersion` (contexto *Catalog*)

Cada entrada del **registro de copias** es una versión.

```rust
pub struct BackupVersion {
    id: VersionId,
    plan: PlanId,
    server: ServerId,
    run: RunId,
    kind: SourceKind,                 // Database | Files
    created_at: DateTime<Utc>,
    file: RepositoryPath,             // relativa a la raíz del repositorio
    original_size: ByteSize,          // .sql o ficheros sin comprimir
    stored_size: ByteSize,            // .zip
    sha256: Sha256,
    contents: ContentsSummary,        // tablas/filas o nº de ficheros/directorios
    pinned: bool,
    status: VersionStatus,            // resumen de las copias: Available | Missing | Corrupt | Deleted{reason, at}
    copies: Vec<VersionCopy>,         // una por destino de la tarea (§6.11)
}

pub struct VersionCopy {
    destination: DestinationId,
    state: CopyState,                 // Pending | Available | Missing | Corrupt | Failed{error} | Deleted{reason, at}
    key: Option<KeyId>,               // identidad age con la que se cifró (§16.1)
    stored_size: Option<ByteSize>,    // tamaño en el destino (cifrado incluido)
    sha256: Option<Sha256>,           // del fichero tal como está en el destino
    stored_at: Option<DateTime<Utc>>,
    last_verified_at: Option<DateTime<Utc>>,
}

pub enum DeletionReason { Retention{rule: String}, Manual, MissingOnDisk, Transferred{to: DestinationId} }
```

**Invariantes**: una versión `pinned` no se puede borrar por retención ni a mano sin desprotegerla antes; `Deleted` es un estado final (la entrada **se mantiene en el registro** como histórico y solo se borra el fichero); `pinned` protege la versión en todos los destinos; la versión pasa a `Deleted` solo cuando lo están todas sus copias; una copia `Pending` se entrega siempre desde la copia del principal.
**Eventos**: `VersionRecorded`, `VersionPinned`, `VersionUnpinned`, `VersionDeleted`, `VersionVerified`, `VersionCorruptDetected`, `VersionCopyStored`, `VersionCopyPending`, `VersionCopyFailed`, `VersionCopyDeleted`.

**Detalle de lo implementado**: cada copia guarda además su papel (`Primary` o `Copy`) y desde cuándo está pendiente (`pending_since`, la regla de 3 días de §10.10). `status` resume las copias: `Available` si alguna lo está, si no `Corrupt` si alguna lo está, si no `Missing`; sus cambios siguen emitiendo `VersionVerified`, `VersionCorruptDetected` y `VersionMissingDetected`. `delete_copy` aplica la retención de un destino (y falla si la versión está protegida o si es la copia del principal con copias pendientes); `delete` borra todas. Las versiones anteriores a la migración 0010 tienen una copia en *Este Mac* con el estado que tenían. El `RetentionEvaluator` se aplica a la "vista" de cada destino (`BackupVersion::as_seen_in`) desde `DestinationRetention`.

**Concurrencia** (migración 0021): `BackupVersion` lleva `version` y el repositorio guarda con `WHERE version = ?` (`0` = nueva: inserta), devolviendo `Conflict` si otro la cambió entretanto, como `Server` y `BackupPlan`. Muchos componentes cambian la misma versión a la vez (retención, cuota, sincronizador, verificación, transferencias, `PinVersion`, `UnpinVersion`, `DeleteVersion`, la copia previa): todos pasan por `catalog_update::update_version`, que vuelve a leer, vuelve a decidir sobre lo leído y reintenta (5 intentos). La retención, la cuota, `DeleteVersion` y la limpieza de una transferencia **registran primero** el borrado de la copia (con la versión leída) y **después** borran el fichero: una versión protegida entretanto nunca se borra, y un fichero que no se pudo borrar queda para el sincronizador, que borra los ficheros de las copias borradas (§10.6) y al que se avisa en ese momento. `RebuildCatalog` no reintenta: un conflicto deshace su transacción y basta con repetirlo.

**Versiones deduplicadas** (ADR-013): `BackupVersion` gana `format: VersionFormat` (`Zip` en todas las anteriores) y, con `Dedup`, `dedup: Option<DedupStats>`:

```rust
pub struct DedupStats {
    logical_bytes: ByteSize,     // lo que ocupan sus ficheros sin deduplicar (= original_size)
    new_raw_bytes: ByteSize,     // fragmentos nuevos, sin comprimir
    new_stored_bytes: ByteSize,  // lo que añadió al principal (paquetes + árbol)
    reused_bytes: ByteSize,      // ficheros reutilizados del árbol anterior o fragmentos que ya estaban
    files_read: u64, files_reused: u64, chunks_total: u64, chunks_new: u64,
    key: DedupKeyId,             // época de la clave de deduplicación
    parent: Option<VersionId>,   // el árbol anterior usado para detectar cambios
}
```

- `file` es la ruta del **árbol** (`<servidor>/<tarea>/<versión>.tree.zst`); `sha256` es el SHA-256 del árbol comprimido **antes** de cifrar (igual en todos los destinos); `stored_size` es `new_stored_bytes`.
- En cada copia, `VersionCopy.stored_size` es lo que esa entrega **añadió a ese destino** (paquetes nuevos y árbol) y `sha256` el del árbol tal como está guardado (cifrado o no). Borrar la copia es borrar su árbol; el espacio lo libera la compactación (§7.5).
- `is_transferred` y `copy_transferred` (§6.11.2) aceptan una copia deduplicada cuando el árbol del destino nuevo coincide con `sha256` (descifrado) y todos sus fragmentos están en el índice del destino nuevo.

### 6.6 Value Objects

`ServerId`, `PlanId`, `RunId`, `VersionId`, `DestinationId` (UUID v7) · `Host` · `Port` · `CronExpr` · `RetentionPolicy` · `ByteSize` · `Sha256` · `Glob` · `RemotePath` · `RepositoryPath` · `CompressionLevel(0..=9)` · `NamingTemplate` · `VolumeUuid` · `BucketName` · `AgeRecipient` · `VersionFormat` · `ChunkId` y `PackId` (32 bytes) · `DedupKeyId` (8 bytes) · `DedupStats` · `RateLimit` (≥ 64 KB/s) · `BandwidthWindow` · `BandwidthPolicy`.
Todos se validan en el constructor (`TryFrom`).

### 6.7 Servicios de dominio

- `RetentionEvaluator`: es puro. Recibe la política, las versiones y la hora actual, y devuelve las versiones que se borran con su motivo (§7).
- `NextFireCalculator`: recibe `Schedule` y `Clock`, y devuelve la próxima ejecución y las N siguientes, que se usan en la vista previa. Trabaja en la zona horaria que recibe; la app usa `SystemCalendar` (infraestructura), que lee la zona del sistema en cada cálculo, así que un cambio de zona se sigue sin reiniciar. Las expresiones cron se leen con croner 5 con `sloppy_ranges` (`0/15` sigue siendo válido).
- `VersionNamer`: genera `2026-11-26_031500.zip` (UTC, ordenable). Si coincide con un nombre existente añade `_2`. En modo incremental, el mismo nombre con `.tree.zst`.
- `ChangeDetector` (ADR-013): decide, fichero a fichero, si una versión deduplicada **reutiliza** la fila del árbol anterior o **lee** el fichero (§10.15).
- `PrunePlanner` (ADR-013): con los árboles presentes y el índice, decide qué paquetes se borran y cuáles se rehacen (§10.16).
- `SharedSpace` (ADR-013): lo atribuido a cada tarea y lo exclusivo de un conjunto de versiones en un repositorio deduplicado (§7.5).

### 6.8 Agregado `ContainerInventory` (contexto *Containers*)

Uno por servidor con acceso Docker (`id = ServerId`). Guarda **lo último que se sabe** de sus contenedores y decide qué cambios son relevantes. Arka **observa** los contenedores, no los controla.

```rust
pub struct ContainerInventory {
    server: ServerId,
    reachability: DockerReachability,          // Unknown | Reachable{engine_version} | Unreachable{since, reason}
    containers: Vec<ObservedContainer>,
    observed_at: Option<DateTime<Utc>>,
    version: u64,
}

pub struct ObservedContainer {
    id: ContainerId,                           // id de Docker (64 hex), validado
    name: ContainerName,
    image: ImageRef,                           // "mysql:8.4"
    project: Option<ComposeProject>,           // etiqueta com.docker.compose.project
    state: ContainerState,                     // Created | Running | Paused | Restarting | Exited{code, oom_killed} | Dead
    health: ContainerHealth,                   // None | Starting | Healthy | Unhealthy
    restarts: RestartHistory,                  // reinicios dentro de la ventana de detección
    started_at: Option<DateTime<Utc>>,
}
```

- `inventory.observe(snapshot, now)` compara la observación con lo conocido y registra eventos **solo en las transiciones**. Una observación idéntica no genera nada.
- `inventory.mark_unreachable(reason, now)` se usa cuando la conexión o la API fallan con la monitorización activa. **Desactivar** la monitorización no lo marca como inaccesible: el inventario se congela tal cual, con su fecha.
- **Bucle de reinicios**: 3 o más reinicios en 10 minutos.
- **Invariantes**: un contenedor aparece una sola vez por `ContainerId`; `Exited{code}` solo con `code ≥ 0`; no se observa nada con `observed_at` anterior al último.
- **Eventos**: `ContainerDiscovered`, `ContainerStateChanged{from, to}`, `ContainerHealthChanged{from, to}`, `ContainerRestartLoopDetected`, `ContainerVanished`, `DockerUnreachable`, `DockerReachable`.
- Las **métricas** (CPU, memoria, red y E/S) **no** forman parte del agregado: son telemetría (§10.5); solo su histórico agregado se guarda, fuera del dominio.
- **Acciones** (fase 3, RF-32): `ContainerAction::{Start, Stop, Restart, ViewLogs}`. `action.authorize(name, confirmation)` exige que el usuario confirme con el nombre del contenedor (lo escribe para parar y reiniciar). `inventory.record_action(id, action, outcome, now)` emite `ContainerActionPerformed { action, outcome: Done | AlreadyInState | Failed{message} }` también si falla: es la auditoría. El estado nuevo llega con la observación siguiente, nunca desde la acción.

**Detalle de lo implementado** (`domain::containers`):

- **Recreación**: un contenedor con el mismo nombre y otro id emite `ContainerRecreated { old_id, new_id }` (no `Vanished` + `Discovered`); su historial y su grupo siguen por el nombre.
- **Latido**: además de las transiciones, `observe` emite `ContainerInventoryObserved` como mucho cada 5 min, para que el read model muestre "último inventario: hace X" sin escribir en cada muestra. `ObserveContainers` y `MarkDockerUnreachable` son comandos internos (sin IPC, sin transacción propia: el handler solo guarda si hay eventos pendientes).
- `ContainerMonitoringChanged { from, to }` viaja como evento de este contexto (`DomainEvent::Containers(ContainerEvent)`, como `Restore`), aunque lo emite `Server`.
- **Estado visible** (`ContainerStatus::of`, puro): la tabla de §14.8; `worst()` da la prioridad del agregado. Los umbrales de CPU y memoria los aplica la UI sobre la telemetría.

### 6.9 Agregado `ContainerGroup` (contexto *Containers*)

Sirve para **ordenar** la vista según lo que significa cada contenedor ("Tienda online", "Observabilidad", "Herramientas internas"), aunque estén en servidores distintos. Es pura organización: un grupo **nunca** cambia nada en los servidores ni en la monitorización.

```rust
pub struct ContainerGroup {
    id: GroupId,                              // UUID v7
    name: GroupName,                          // único, 1..=48 caracteres
    color: IdentityColor,                     // la paleta de identidad (§6.10.1, §14.5), nunca un hex libre
    icon: Option<IconRef>,                    // un icono de la biblioteca cerrada o una imagen subida (§6.10.1)
    position: u32,                            // orden en la vista
    selectors: Vec<MembershipSelector>,
    version: u64,
}

pub enum MembershipSelector {
    Container      { server: ServerId, name: ContainerName },                       // al arrastrar un contenedor suelto
    ComposeService { server: ServerId, project: ComposeProject, service: String },  // al arrastrar un contenedor de compose
    ComposeProject { server: ServerId, project: ComposeProject },                   // al arrastrar un proyecto entero
    Pattern        { server: Option<ServerId>, name: Option<Glob>, image: Option<Glob> }, // regla escrita a mano
}
```

- **Pertenencia estable**: Docker cambia el id de un contenedor cada vez que se recrea (`docker compose up`, actualizaciones). Por eso las reglas usan nombre, servicio o proyecto, y un contenedor recreado **sigue en su grupo**.
- **Un contenedor, un grupo**: el servicio de dominio `GroupMembershipResolver` (puro) asigna cada contenedor al **primer grupo, por `position`, cuya regla lo cumpla**. Dentro de un grupo, una regla exacta (`Container`, `ComposeService`) gana a un `Pattern`. Los que no cumplen ninguna van a **Sin grupo**, que siempre existe y no se puede borrar.
- **Mover un contenedor** (arrastrar o "Mover a grupo") quita sus reglas exactas de los demás grupos y añade una al destino, en la misma transacción. Si aun así le gana un `Pattern` de un grupo anterior, la UI lo avisa ("La regla *db-** de *Bases de datos* tiene prioridad") y ofrece subir el grupo de destino.
- **Borrar un grupo** solo devuelve sus contenedores a *Sin grupo*.
- Las reglas que ya no encuentran nada se conservan (el contenedor puede volver) y se muestran como "sin coincidencias".
- **Invariantes**: nombre único; posiciones consecutivas desde 0; sin reglas duplicadas en un mismo grupo; un `Pattern` necesita al menos `name` o `image`.
- **Eventos**: `ContainerGroupCreated`, `ContainerGroupRenamed`, `ContainerGroupAppearanceChanged`, `ContainerGroupsReordered`, `ContainerGroupSelectorsChanged`, `ContainerGroupDeleted`. Todos quedan en la auditoría de configuración.

### 6.10 Agregado `ServerGroup` (contexto *Inventory*)

Agrupa **servidores** (no contenedores) para organizar el esquema principal, las tareas y el registro.

```rust
pub struct ServerGroup {
    id: ServerGroupId,        // UUID v7
    name: ServerGroupName,    // 1..=40 caracteres, único sin distinguir mayúsculas
    appearance: Appearance,   // color de identidad (None = acento de la app) e icono (§6.10.1);
                              // la MISMA paleta que ContainerGroup (§14.5, --identity-1…12)
    position: u32,            // orden en el esquema y en las listas
    version: u64,
}
// En Server: group: Option<ServerGroupId>
```

- **La pertenencia vive en `Server`** (`server.move_to_group(Some(id) | None, now)`), no en el grupo. Así mover un servidor modifica un solo agregado y el grupo no crece con listas de IDs. A diferencia de los contenedores, un servidor tiene un id estable, así que no hacen falta reglas de pertenencia.
- **Invariantes**: el nombre es único; borrar un grupo **no borra servidores**, que pasan a "Sin grupo" (el handler los mueve en la misma transacción); `reorder` recibe la lista completa y asigna posiciones consecutivas desde 0.
- **Eventos**: `ServerGroupCreated`, `ServerGroupRenamed`, `ServerGroupAppearanceChanged`, `ServerGroupsReordered`, `ServerGroupDeleted` y `ServerMovedToGroup{from, to}`. Todos quedan en la auditoría de configuración. (Antes de la migración 0004 existía `ServerGroupRecolored`: el códec del outbox lo lee como `ServerGroupAppearanceChanged`, con el color traducido.)
- Las acciones de grupo (copiar todo, activar o desactivar) son **comandos de aplicación** que iteran sobre las tareas de sus servidores. El grupo no contiene tareas.
- `IdentityColor`, `IconRef` y `Appearance` son value objects compartidos (`shared/`) entre servidores, `ServerGroup` y `ContainerGroup`. Sustituyen al antiguo `GroupColor` (`group-1…8`), que la migración 0004 traduce a la paleta de identidad (índigo → `identity-8`, violeta → 9, fucsia → 11, rosa → 12, celeste → 6, cian → 5, arena → 1 y pizarra → 7).

### 6.10.1 Apariencia de servidores y grupos

Servidores y grupos de servidores tienen una **apariencia** opcional:

```rust
pub struct Appearance {
    color: Option<IdentityColor>,   // None → hereda (servidor → grupo → acento de la app)
    icon: Option<IconRef>,          // None → icono por defecto (según el tipo de servidor o "grupo")
}

pub enum IdentityColor {
    Palette(PaletteColor),          // uno de los 12 tonos de identidad (§14.5)
    Custom { hue: u16 },            // 0..360: tono libre; la app fija luminosidad y croma en OKLCH
}

pub enum IconRef {
    Library(IconKey),               // clave de una lista cerrada de iconos (server, database, cloud, store…)
    Image(ImageId),                 // imagen subida por el usuario (§13, tabla `images`)
}
```

- El color es solo un **tono**: luminosidad y croma los fija la app, así que cualquier elección mantiene el contraste y las tonalidades de estado (§14.3). Los tonos libres que caen en las zonas reservadas a error y aviso (rojos y ámbares) se desplazan automáticamente al tono permitido más cercano, y la UI lo indica.
- **Comandos**: `SetServerAppearance(server, color?, icon?)` y `SetServerGroupAppearance(group, color?, icon?)`. `RecolorServerGroup` pasa a ser un caso de este último. **Eventos**: `ServerAppearanceChanged`, `ServerGroupAppearanceChanged`.
- **Imágenes** (`ImageId`, contexto *Inventory*): `UploadImage(bytes)` valida que sean PNG, JPEG, WebP o GIF (no se aceptan SVG, para evitar scripts incrustados), de 5 MB como mucho. Se **decodifica y se vuelve a codificar** a PNG cuadrado de 256 × 256 (recorte centrado, sin metadatos EXIF), lo que neutraliza ficheros maliciosos. Se guarda en SQLite, deduplicada por SHA-256. Una imagen que ya no usa nadie se borra al quitarla del último servidor o grupo.
- **Consulta** `GetImage(id) → bytes`, servida por el protocolo `arka-image://localhost/<id>` (en Windows, `http://arka-image.localhost/<id>`; la UI construye la URL con `convertFileSrc(id, 'arka-image')`). Se elige el protocolo y no bytes por IPC porque los iconos aparecen muchas veces por pantalla: el webview los decodifica fuera del hilo principal y los cachea por URL, y un id nunca cambia de contenido (imágenes inmutables y deduplicadas), así que la respuesta lleva `Cache-Control: immutable` y el SHA-256 como `ETag`. Por IPC viajarían como un array JSON (~4× el PNG). La CSP añade `arka-image: http://arka-image.localhost` a `img-src`.

**Detalle de lo implementado**

- **Tonos reservados** (grados OKLCH): rojo `[350°, 45°)` y ámbar `[45°, 110°)`; se permite el arco `[110°, 349°]`. Un tono reservado se desplaza al extremo permitido más cercano (el corte está en 50°: `[50°, 110°)` → 110°, `[350°, 50°)` → 349°). El dominio guarda el tono ya desplazado (`Hue::shift`) y la UI aplica la misma regla para avisar en el editor.
- **Paleta de 12** (`PaletteColor`, `identity-1…12`, tonos 128°, 150°, 170°, 190°, 210°, 232°, 255°, 275°, 295°, 312°, 328° y 345°: lima, verde, esmeralda, turquesa, cian, celeste, azul, índigo, violeta, púrpura, fucsia y rosa). Un grupo nuevo toma el primer tono libre en un orden que salta por el círculo. El acento de la app (lo que no tiene color) es el tono 163°.
- **Iconos**: `IconKey` es una lista cerrada de **60** claves (`ICON_KEYS`: infraestructura, negocio, contenido, personas y lugares, símbolos) que la UI asocia a `lucide-react` y nombra en i18n. Formato almacenado: `color` = `identity-N` | `hue:NNN`; `icon` = `lib:<clave>` | `img:<uuid>`.
- **Imágenes**: `ImageFormat::sniff` reconoce la firma (nunca la extensión), rechaza vacíos, > 5 MiB, SVG y desconocidos; la infraestructura (`PngImageNormalizer`, crate `image`, en `spawn_blocking`) lee primero la cabecera y rechaza lados de más de 8192 px antes de decodificar (bombas de descompresión), decodifica con límite de memoria, recorta el cuadrado central, reescala a 256 × 256 (Lanczos) y codifica un PNG nuevo (solo `IHDR`, `IDAT` e `IEND`: sin EXIF, XMP, ICC ni texto). De un GIF animado se usa el primer fotograma. La UI recorta en el navegador antes de enviar (zoom y arrastre) y manda un PNG de 256 px en base64 (`uploadImage(dataBase64)`).
- **Borrado**: al cambiar la apariencia, quitar un servidor o borrar un grupo, la imagen anterior se borra si ya nadie la usa; cada subida purga además las imágenes huérfanas de más de 1 hora (un editor que se canceló tras subir).

### 6.13 Color de identidad (servicio de dominio)

`IdentityResolver::color_for(server, group?) → IdentityColor` aplica la herencia servidor → grupo → acento. Es puro y se usa en las proyecciones del esquema, así que la UI recibe ya el color resuelto de cada servidor, recurso y línea.

Implementación: vive en `inventory` y devuelve `ResolvedIdentity { color?, source: Own | Group | Accent }`. La proyección desnormaliza el color del grupo en `rm_servers.group_color` (se refresca al cambiar la apariencia del grupo o la pertenencia), y las consultas `GetSchematic`, `ListServers`, `GetServer`, `ListPlans` y `ListServerGroups` devuelven `identity: IdentityDto { color?, hue, source, icon? }` en cada servidor, recurso (el de su servidor), tarea (`serverIdentity`) y grupo.

### 6.11 Agregado `Destination` (contexto *Storage*)

Un **destino** es un lugar donde se guardan versiones ([ADR-011](adr/0011-destinos-de-guardado-y-cifrado.md)). La versión siempre se construye y se verifica en el staging de este Mac; los destinos solo la reciben.

```rust
pub struct Destination {
    id: DestinationId,                // UUID v7
    name: DestinationName,            // "Pendrive azul", "R2 · offsite"; único
    kind: DestinationKind,
    location: DestinationLocation,
    encryption: Option<DestinationEncryption>,
    quota: Option<DestinationQuota>,  // espacio máximo que puede ocupar Arka aquí (§6.11.3)
    bandwidth: Option<BandwidthPolicy>, // límite de subida y bajada de este destino (§10.17)
    status: DestinationStatus,        // Connected | Disconnected{since} | Unavailable{reason}
    enabled: bool,
    version: u64,
}

pub enum DestinationKind {
    ThisMac, ExternalDisk, UsbStick, NetworkShare,                      // volúmenes
    Sftp, Ftp, WebDav, S3Compatible { provider: S3Provider },           // remotos
    GoogleDrive, Dropbox, OneDrive,                                     // remotos con OAuth
}
pub enum S3Provider { Aws, CloudflareR2, BackblazeB2, Wasabi, Minio, Other }

pub enum DestinationLocation {
    Volume { volume_uuid: VolumeUuid, root: RelativePath, share: Option<ShareUrl> }, // share: smb://nas/backups si Arka lo monta
    Sftp   { host: Host, port: Port, user: String, auth: SshAuth, host_key: Option<HostKeyFingerprint>, root: RemotePath },
    Ftp    { host: Host, port: Port, user: String, secret: SecretRef, security: FtpSecurity, root: RemotePath },
    WebDav { url: HttpsUrl, user: String, secret: SecretRef },
    S3     { endpoint: Option<HttpsUrl>, region: String, bucket: BucketName, prefix: RemotePath, credentials: SecretRef },
    OAuth  { account: String, folder: RemotePath, token: SecretRef },  // Drive, Dropbox, OneDrive
}

pub struct DestinationEncryption {
    recipient: AgeRecipient,          // clave pública X25519: no es secreta
    key: KeyId,                       // cambia al rotar la clave
    previous: Vec<(KeyId, AgeRecipient)>,
    enabled_at: DateTime<Utc>,
}
```

- **Por defecto** existe el destino *Este Mac* (`~/ArkaBackups`), principal de todas las tareas. Con solo ese destino, Arka funciona como en la v0.3.
- **Volúmenes**: se identifican por el UUID del volumen y una ruta relativa, nunca por `/Volumes/<nombre>`, que cambia. El tipo (`ThisMac`, `ExternalDisk`, `UsbStick` o `NetworkShare`) se detecta con DiskArbitration al darlo de alta y el usuario lo puede corregir; solo cambia el icono y los avisos.
- **Estado de conexión**: lo actualizan el `VolumeWatcher` y las comprobaciones de los destinos remotos, igual que `ServerHealth` en los servidores.
- **Cifrado**: el agregado solo guarda datos **públicos** (la clave pública y su id). La identidad privada vive cifrada con la contraseña dentro del propio destino, y la contraseña nunca entra en el dominio (§16.1). Desactivar el cifrado solo afecta a las versiones siguientes.
- **Invariantes**: nombre único; el tipo es coherente con la ubicación (un tipo de volumen exige `Volume`, `Sftp` exige `Sftp`…); un destino que es principal o copia de alguna tarea no se puede borrar (primero se cambian los destinos de esas tareas); un volumen de solo lectura no se puede dar de alta.
- **Eventos**: `DestinationAdded`, `DestinationUpdated`, `DestinationRemoved`, `DestinationConnected`, `DestinationDisconnected`, `DestinationEncryptionEnabled`, `DestinationEncryptionDisabled`, `DestinationPasswordChanged` y `DestinationKeyRotated`. Todos, salvo conectar y desconectar, quedan en la auditoría de configuración.
- **Eventos de las copias incrementales y del ancho de banda** (ADR-013): `DedupRepositoryInitialized { repo_id, key }` (la primera escritura incremental en el destino), `DedupRepositoryPruned { packs_deleted, packs_repacked, bytes_freed, bytes_rewritten }` (actividad, §10.16), `DedupRepositoryDamaged { packs }` (alerta, §10.8) y `DestinationBandwidthChanged { from, to }` (auditoría de configuración). En *Inventory*, `ServerBandwidthChanged`; en *Tasks*, `PlanFormatChanged`.

**Detalle de lo implementado**

- **Contexto** `domain::storage` (`Destination`, `DestinationKind`, `DestinationLocation`, `DestinationStatus`, `StorageEvent`); `PlanTarget`/`PlanTargets`/`TargetRole` en `tasks` y `VersionCopy`/`CopyState` en `catalog`. Los eventos viajan como `DomainEvent::Storage(StorageEvent)`; `TargetsChanged` es un evento de *Tasks*.
- **Tipos de la fase 2**: `ThisMac`, `ExternalDisk`, `UsbStick`, `NetworkShare`, `Sftp` y `Ftp` (S3 y WebDAV llegan en la fase 3, abajo; OAuth en la 4).
- **Ubicación**: `ThisMac` (la carpeta del repositorio de los ajustes, `repository_root`: solo el destino por defecto, con id fijo `00000000-0000-7000-8000-000000000001`), `Volume { volume, root, share? }` y `Remote { host, access, root }`, donde `access` es un `Access::Sftp` o `Access::Ftp` igual que en un servidor (sus `SecretRef` se derivan del id del destino, y las huellas TOFU viven en él).
- **Acceso remoto**: el `Access::Sftp` de un destino admite las mismas variantes de autenticación que el de un servidor (`SshAuth::Password` o `PrivateKey` con frase de paso; si la clave está cifrada o no existe, `engines::ssh_auth` prueba el agente SSH). `BrowseDestination` acepta un borrador remoto con sus credenciales **en memoria** (nunca escribe el llavero desde una consulta) para explorar las carpetas tras un «Probar» correcto, sin guardar el destino antes.
- **Estado**: `Unknown`, `Connected { since }`, `Disconnected { since }` o `Unavailable { reason, since }`. Pasar a `Unavailable` emite **`DestinationError { code, message }`** (credenciales rechazadas, solo lectura…), que abre la alerta "Destino con error".
- **`DestinationEncryption`** guarda los datos públicos del cifrado (`AgeRecipient`, `KeyId`) y es `None` si el destino no cifra; el pipeline y el sincronizador llaman al puerto `CopyEncryptor`, que devuelve el fichero cifrado y su sufijo (`.age`).
- **Invariantes** añadidos: el destino por defecto no se puede borrar ni cambiar de tipo; solo hay un `ThisMac`; un volumen de origen no puede ser destino de su propia tarea (`check_targets`).

**Detalle de lo implementado**

- **Dominio**: `Destination::enable_encryption(recipient, key, previous)`, `disable_encryption`, `password_changed(with_recovery_key)` y `rotate_key(recipient, key)` (la clave actual pasa a `previous`), con `DestinationEncryptionEnabled { key }`, `DestinationEncryptionDisabled`, `DestinationPasswordChanged { with_recovery_key }` y `DestinationKeyRotated { from, to }` (auditoría de configuración). Errores nuevos: `EncryptionState` (ya cifra / no cifra) y `WeakPassword`. La fortaleza es un servicio puro (`password_strength` 0–4, `check_password`: 12 caracteres y fortaleza 3 como mínimo); la UI muestra la misma escala. En las copias, `VersionCopy.key` (el `KeyId` con que se cifró) dice si la copia es `.zip.age`: `BackupVersion::copy_file(destino)` da su nombre, `seal_copy(destino, key)` la marca (y almacenar la copia de nuevo la deja en claro hasta que se vuelva a sellar: una copia que fue cifrada y se entrega en un destino que ya no cifra olvida la clave anterior), y `copy_resealed(from, to, stored, content, key)` registra una copia que una transferencia descifró, comprobó su contenido contra la huella de la versión (`content`, o `CopyNotTransferred`) y volvió a cifrar (con otra clave o en claro); la copia queda marcada como *contenido verificado* (igual que las que cifran una ejecución o el sincronizador, `seal_checked_copy`, y las guardadas antes de existir la marca, migración 0026), y `is_transferred` lo exige cuando las claves difieren (los ficheros cifrados con claves distintas no se pueden comparar por su SHA-256 almacenado).
- **Puerto `Encryptor`** (`application::storage::crypto`, adaptador `infrastructure::encryption::AgeEncryptor`, crate `age`, todo en `spawn_blocking`): claves X25519 nuevas, identidades selladas con scrypt (`age -p`), cifrado y descifrado de ficheros en *streaming* (devuelven el SHA-256 del fichero escrito), y de bytes. El `KeyId` son los 16 primeros caracteres hexadecimales del SHA-256 de la clave pública. La **identidad** de un destino es un fichero de identidades de `age` con **todas** sus claves (la más nueva primero), así que `age -d -i identidad.txt` abre cualquier copia que hiciera.
- **Clave de recuperación**: 24 palabras de la lista BIP-39 inglesa (256 bits aleatorios más 8 de comprobación); `PrepareDestinationEncryption` la genera para la hoja (no escribe nada) y el comando la recibe de vuelta. Sella una segunda copia de la identidad como si fuera una contraseña (`identity.recovery.age`): `age -d` la abre con las 24 palabras.
- **Cifrar sin contraseña**: el gancho `CopyEncryptor` es ahora `SealingCopies` (sobre el `Encryptor`): en `Storing` y en el sincronizador cifra la versión del staging con la clave **pública** del destino (`<fichero>.<destino>.age`) y la entrega como `<versión>.zip.age` con su `.sha256` (del fichero cifrado). El índice de al lado también va cifrado (`.index.sqlite.age`).
- **Desbloquear** (`DestinationKeys`): las identidades que el usuario abre (`UnlockDestination`, o al cifrar, cambiar la contraseña o rotar) se guardan **en memoria** 30 min desde su último uso; "Recordar en el llavero" guarda la **contraseña** (`arka/destination/<id>/encryption`) y la identidad se abre con ella cuando hace falta. `LockDestination` olvida las dos. Leer una copia cifrada con el destino bloqueado responde `destination_locked` (los detalles llevan el id del destino) y la UI pide la contraseña.
- **Desactivar** solo afecta a las copias siguientes: las claves se quedan en el destino (abren las copias anteriores). Volver a activarlo exige la contraseña de esas claves (`previousPassword`), que siguen dentro de la identidad nueva, y da una clave de recuperación nueva. **Rotar** también renueva la clave de recuperación (la hoja nueva sustituye a la anterior).

**Detalle de lo implementado (RF-36)**

- **Tipos y ubicaciones**: `DestinationKind` gana `S3Compatible` y `WebDav` (planos, como `Sftp`/`Ftp`: el proveedor vive en la ubicación, no en el tipo, para no cambiar la columna `kind` ni su lista; es la misma desviación que `Remote { host, access, root }`). `DestinationLocation::S3 { provider, endpoint?, region, bucket, prefix, path_style, access_key, secret }` y `DestinationLocation::WebDav { url, root, user, secret }`. Value objects nuevos en `domain::storage`: `S3Provider` (`aws`, `cloudflareR2`, `backblazeB2`, `wasabi`, `minio`, `other`), `HttpsUrl` (solo `https://`, sin credenciales, consulta ni `..`; `http://` **solo** a `localhost`, `127.x` o `[::1]`, donde nada cruza la red), `BucketName` (3–63, letras, dígitos, `.`, `-` y `_`, alfanumérico en los extremos, no una IP; `dns_safe` decide el estilo de dirección), `S3Region` y `AccessKeyId` (identificador, como un usuario). `check_kind` exige un endpoint a todo proveedor que no sea Amazon S3 (que lo deriva de la región: `https://s3.<región>.amazonaws.com`). Un bucket con puntos o mayúsculas va siempre con *path-style* (el certificado comodín no cubre `a.b.endpoint`).
- **Secretos**: la clave secreta de S3 y la contraseña de WebDAV van al llavero como `arka/<id del destino>/s3/secret` y `arka/<id>/webdav/password` (`SecretRef` en la ubicación; nunca en SQLite ni en los logs). Al editar, una clave vacía conserva la guardada; quitar el destino la borra. `location_json` gana las variantes `s3` y `web_dav` (sin migración: es JSON).
- **Grupos de la pantalla Destinos**: S3 en *Nube*; WebDAV en *Red* (con NAS, SFTP y FTP), como dice §14.4.
- **"Probar"** (`TestDestination`): además de la conexión y las credenciales (`HEAD` del bucket o `PROPFIND` de la colección), escribe y borra un objeto de prueba en `.arka/probe/` (unas credenciales de solo lectura también listan), y con `measure` la medida rápida de 16 MB.
- **Almacén**: `infrastructure::destinations::CloudDestinationStore` sobre dos *backends* (`S3Backend`, `WebDavBackend`) y el cliente de `arka_engines::cloud` (ver §11.4 y la enmienda del ADR-011). Mantiene la estructura de §12.1 (marcador `.arka-repository.json`, `.sha256` antes de la versión, índice de al lado, `.arka/`), comprueba el tamaño escrito, y el *scan* lee `.arka/catalog.json` y un único listado (las versiones sin entrada en el catálogo salen como ilegibles). Las lecturas (`open`) son en *streaming*, así que restaurar, explorar o transferir desde la nube no descarga nada entero a memoria. `CatalogReadStore::local_file` ya no devuelve la ruta de *Este Mac* de una versión que no está en este equipo cuando hay destinos remotos: devuelve `None` y los lectores (restaurar, explorador de datos) la abren del destino que la tiene (antes, una versión guardada solo en un servidor SFTP/FTP fallaba al restaurar por buscarla en *Este Mac*).

---

### 6.11.1 Velocidad y fiabilidad de los destinos

> Responde a: *¿qué destino es mejor para esta tarea?* y *¿cuánto va a tardar esta copia aquí?*

- **Medida, no declarada**: el `DestinationStats` de cada destino guarda la **mediana móvil** de la velocidad de escritura y de lectura de sus últimas 10 transferencias de más de 50 MB (entregas de `Storing` y del sincronizador, restauraciones y verificaciones), la latencia de abrir una escritura y la **disponibilidad** (porcentaje de comprobaciones y entregas que encontraron el destino conectado en los últimos 30 días) y la **tasa de éxito** de las entregas. Es un read model proyectado de los eventos de copias (`rm_destination_stats`), no parte del agregado.
- **Medir ahora**: "Probar" (y el asistente de alta) mide la velocidad escribiendo y leyendo un fichero temporal de 64 MB (16 MB en destinos remotos lentos; se aborta a los 30 s) con la misma escritura atómica y lo borra; queda como primera muestra.
- **Niveles de velocidad** (servicio de dominio puro `SpeedTier::from(write_mbps)`; los umbrales son de escritura sostenida):

| Nivel | Escritura | Icono (`lucide`) | Ejemplo típico |
|---|---|---|---|
| **Tortuga** | < 5 MB/s | `turtle` | FTP por internet, pendrive USB 2.0 viejo |
| **Lento** | 5–25 MB/s | `snail` | SFTP remoto, NAS por Wi-Fi |
| **Normal** | 25–100 MB/s | `gauge` | NAS por cable, pendrive USB 3 |
| **Rápido** | 100–400 MB/s | `rabbit` | disco externo USB 3, NAS 10 GbE |
| **Rayo** | > 400 MB/s | `zap` | SSD interno o externo por Thunderbolt/USB-C |
| *Sin medir* | — | `gauge` atenuado | destino nuevo sin transferencias |

- **Dónde se ve**: el icono del nivel junto al nombre del destino (nodo del esquema, tarjetas de Destinos, paso *Destinos* del asistente de tareas y del de restauración), con *tooltip* "Rápido · 184 MB/s escribiendo · 212 MB/s leyendo · disponible el 99 % · medido hace 2 h". En la línea Mac → destino, la velocidad real de la entrega en curso sigue siendo la de las partículas (§14.3): el nivel es la referencia y las partículas lo que pasa ahora. El nivel nunca usa los colores de estado; con movimiento reducido es solo icono y texto.
- **Grosor de la línea**: la línea Mac → destino es más o menos gruesa según el nivel (Tortuga 1,25 px · Lento 1,75 · Normal 2,25 · Rápido 2,75 · Rayo 3,25), así que de un vistazo se ve cuál es la "autopista". El estado se suma encima sin perder la lectura: *Copiando* añade 1 px y el *glow*, y el tono, el patrón y la insignia siguen siendo los de la tabla de §14.3. Las partículas de una entrega en curso también van más densas en las líneas más gruesas. Sin medir, la línea usa el grosor *Normal*. El grosor cambia con `stateCrossfade` cuando cambia el nivel; con movimiento reducido, sin transición. Así el grosor nunca es el único indicador: el icono y el *tooltip* dicen lo mismo.
- **Estimaciones**: con la velocidad y el tamaño de la última versión de cada tarea, el paso *Destinos* muestra "~4 min por copia aquí" en cada destino, y el detalle del destino el tiempo de una entrega completa de sus copias pendientes. Una estimación sin muestras se marca como aproximada.
- **Recomendación**: el asistente marca **"Recomendado como principal"** el destino con mejor puntuación entre los conectados, ponderando disponibilidad (el principal tiene que estar siempre), velocidad y espacio libre para las próximas copias (§10.9); y **"Recomendado como copia fuera de este equipo"** el mejor que no sea un volumen local. Avisa si se elige como principal un destino *Tortuga* o con disponibilidad < 90 % ("Las copias tardarán ~40 min y este destino a menudo no está conectado: mejor como copia"). Es una sugerencia: nunca cambia nada sola.
- **Degradación**: si la velocidad medida cae a menos de la mitad de su mediana en tres entregas seguidas, el destino muestra un aviso discreto ("Más lento de lo habitual") en su panel; no abre una alerta.
- **Pruebas**: `SpeedTier` en los límites de cada nivel; la mediana con muestras atípicas; la puntuación de la recomendación (propiedades: un destino desconectado nunca se recomienda como principal, más disponibilidad nunca empeora la puntuación); la medida rápida se borra siempre, también al cancelar.
- **Con límite de ancho de banda** (§10.17): una transferencia que un límite ha frenado marca su muestra (`DestinationSpeedMeasured { throttled: true }`) y **no** cuenta para el nivel, la mediana ni la degradación (mediría el límite, no el destino). La medida rápida de "Probar" nunca se limita. Las estimaciones de tiempo usan el menor entre la velocidad medida y el límite vigente.
- **Con copias incrementales** (ADR-013): las estimaciones por tarea usan los **bytes nuevos** medios de sus últimas versiones (`DedupStats.new_stored_bytes`), no su tamaño lógico.

**Detalle de lo implementado**

- **Dominio** (`domain::storage::speed`, puro): `SpeedTier::from_write_mbps` (MB/s = 10⁶ B/s; los límites de la tabla, 400 MB/s todavía es *Rápido*), `SpeedSample` (dirección, origen —`storing`, `sync`, `transfer`, `restore`, `probe`—, bytes, tiempo y apertura), `summarize` (mediana de las 10 últimas transferencias de ≥ 50 MB por dirección; la medida rápida cuenta siempre; *degradado* si las tres últimas escrituras están por debajo de la mitad de la mediana anterior), `availability` (tiempo conectado en los últimos 30 días según los cambios de conexión: deriva de lo que dice el SDD —"comprobaciones y entregas"—, porque los cambios de estado ya están en el outbox y no hace falta registrar cada comprobación), `score`/`recommend` (disponibilidad 50 %, velocidad 30 % en escala logarítmica, espacio 20 %) y `primary_warning` (*Tortuga* o < 90 %).
- **Muestras**: el evento `DestinationSpeedMeasured` (no es auditoría ni va a la actividad) lo añaden `Storing`, el sincronizador, las transferencias y la medida rápida, solo para transferencias que cuentan. El read model `rm_destination_stats` (migración `0014`, `DestinationStatsProjector`) guarda en JSON las 40 últimas muestras, los cambios de conexión de la ventana y las entregas (`VersionCopyStored`/`VersionCopyFailed`) de 30 días; el resumen se calcula al leer, con el reloj de la consulta.
- **Medir ahora**: `TestDestination { measure: true }` (puerto `SpeedProbe`, adaptador `FileSpeedProbe`): 64 MB de bytes pseudoaleatorios (16 MB en SFTP/FTP) con la escritura atómica del destino en `.arka/probe/`, lectura de vuelta y borrado en una tarea propia (también si se cancela o pasa de 30 s). En un destino guardado queda como primera muestra; en el borrador del asistente solo se muestra.
- **Consultas**: `ListDestinations` añade `speed` (nivel, velocidades en bytes/s, apertura, muestras, fecha, disponibilidad y éxito en tanto por mil, degradado); `GetDestinationAdvice(planId?, sizeBytes?)` da, por destino, la puntuación, "~N min por copia aquí" (aproximado sin muestras: velocidad supuesta por tipo), el tiempo de sus copias pendientes y los avisos de principal, y los recomendados como principal y como copia fuera de este equipo. `PreviewDestinationTransfer` usa la menor de las velocidades medidas de los dos destinos (lectura del origen, escritura del nuevo) y solo marca la estimación como aproximada sin ellas.

### 6.11.2 Transferir un destino a otro

> Responde a: *me he comprado un disco nuevo (o cambio de NAS, o de servidor SFTP): ¿cómo paso ahí mis copias sin perder ninguna?*

Una **transferencia de destino** pasa las copias de un destino **origen** a otro **destino nuevo** (ya dado de alta, o creado en el propio asistente). Es un **trabajo** con progreso, cancelable y reanudable, como una entrega del sincronizador (§10.6).

```rust
pub struct DestinationTransfer {             // agregado pequeño (contexto Storage)
    id: TransferId,                          // UUID v7
    from: DestinationId,
    to: DestinationId,
    mode: TransferMode,                      // Move | Copy
    scope: TransferScope,                    // All | Plans(NonEmpty<PlanId>)
    retarget_plans: bool,                     // las tareas pasan a usar `to` (con el mismo papel y retención)
    remove_source: bool,                      // al acabar, quitar el destino origen (solo Move y si nadie lo usa)
    state: TransferState,                    // Queued → Copying → Retargeting → Cleaning → Succeeded | Failed | Cancelled
    progress: TransferProgress,              // versiones y bytes hechos, saltados y fallidos
}
pub enum TransferMode { Move, Copy }
```

- **Qué se pasa**: cada copia `Available` del origen dentro del alcance, con su `.sha256` y su índice de al lado (§12.3), a la **misma ruta relativa** en el destino nuevo (`<servidor>/<tarea>/<versión>.zip`). Las versiones protegidas (`pinned`) se pasan igual: protegen frente a la retención, no frente a una transferencia. Las copias `Pending`, `Failed` o `Deleted` del origen no se pasan: las pendientes siguen pendientes para el destino que las tenía.
- **Orden seguro** (nada se pierde aunque se corte a mitad):
  1. **Copiar**: por cada copia, lee del origen (en su sitio si es un volumen, `local_file`; si no, en *streaming*), la escribe en el destino nuevo con su escritura atómica (`DestinationStore`), **comprueba el SHA-256** y registra la copia `Available` en el destino nuevo (`VersionCopyStored`). Si el destino nuevo ya tenía esa versión `Available` con la misma huella, se salta. Así, **repetir** una transferencia interrumpida continúa donde se quedó.
  2. **Cambiar las tareas** (si `retarget_plans`): en las tareas del alcance, el destino origen se sustituye por el nuevo con el **mismo papel** (principal o copia) y su retención (`ChangePlanTargets`, en una transacción). Si la tarea ya tenía el destino nuevo como copia y el origen era el principal, el nuevo pasa a principal y se quita la copia repetida. Desde aquí, las copias pendientes de otros destinos se entregan desde el nuevo principal.
  3. **Pasada final**: copia las versiones que se crearon en el origen mientras tanto (una ejecución que guardó allí antes del cambio).
  4. **Limpiar** (solo `Move`): borra del origen cada copia ya verificada en el destino nuevo y la marca `Deleted { reason: Transferred { to } }` (sigue en el registro como histórico). **Nunca** borra una copia que no se haya verificado en el destino nuevo.
  5. Si `remove_source` y ninguna tarea usa ya el origen, lo quita (`RemoveDestination`).
- **Comprobaciones antes de empezar** (`PreviewDestinationTransfer`): los dos destinos conectados; espacio libre en el nuevo para lo que falta por copiar (§10.9), con el aviso si no cabe; límites del sistema de ficheros (FAT32 con versiones de más de 4 GB: esas versiones se listan y se saltan con aviso, y en `Move` se quedan en el origen); duración estimada con la velocidad medida de los dos (§6.11.1); y qué tareas cambiarían. Un destino nuevo que **es el mismo sitio** que el origen (mismo volumen y carpeta, o el mismo servidor y ruta) se rechaza.
- **Cifrado** (§16.1): si los dos destinos usan la misma clave, el fichero cifrado se copia tal cual; si el destino nuevo cifra con otra clave, se descifra del origen (pide su contraseña) y se vuelve a cifrar para el nuevo en *streaming*; si el origen cifra y el nuevo no, el asistente avisa de que las copias quedarán **sin cifrar** y lo exige confirmar.
  - *Implementado*: la decisión es por copia (`VersionCopy.key` frente a la clave del destino nuevo). Descifrar comprueba el SHA-256 del contenido contra el de la versión antes de volver a cifrar; la copia se registra con `copy_resealed`. `TransferDestination` rechaza con `decrypt_not_confirmed` si alguna copia quedaría en claro sin `allowDecrypt`, y con `destination_locked` si hay que descifrar y el origen está bloqueado; `PreviewDestinationTransfer` lo adelanta (`decrypts`, `reencrypts`, `needsUnlock`). Si la sesión caduca a mitad, la transferencia se pausa (reanudable).
- **Versiones incrementales** (ADR-013 punto 6): una versión deduplicada del alcance se pasa enviando **solo los fragmentos que le faltan** al destino nuevo (comparando ids con su índice: la clave de deduplicación es la misma en todos los destinos de esta instalación), leídos del origen (en su sitio si es un volumen; desbloqueado si cifra), reempaquetados y subidos con su segmento; después el árbol, que confirma la copia. Mover libera la copia del origen borrando su **árbol**; sus paquetes los recoge la compactación del origen (§10.16), que se pide al acabar. El resumen cuenta bytes lógicos y bytes realmente enviados. Si la transferencia saca de un destino todas sus versiones incrementales, la compactación final deja `.arka/dedup/` con solo `repo.json` y `RECOVERY.md`. *Implementado* (issue #35): detalle en §10.15; el resumen cuenta las versiones (no los bytes enviados por separado).
- **Concurrencia**: usa el semáforo del sincronizador (una entrega a la vez por destino, sobre el origen y el nuevo), así que no coincide con las entregas de copias pendientes a esos destinos; las ejecuciones siguen funcionando y lo que guarden en el origen lo recoge la pasada final. La retención **no** se aplica al origen ni al nuevo mientras la transferencia esté en curso. Una sola transferencia a la vez por destino. Mantiene la *power assertion*.
- **Errores**: un fallo transitorio (red, volumen desmontado) **pausa** la transferencia (`Failed { resumable: true }`): "Reanudar" sigue donde se quedó. Un error de una versión concreta (ilegible en el origen, huella distinta) la salta con aviso y no la borra del origen. Cancelar deja todo coherente: lo copiado queda registrado en el destino nuevo y el origen intacto.
- **Cambiar la carpeta** de un destino (`MoveDestinationRoot`) es el caso de un mismo destino: en un volumen o servidor donde se puede renombrar, mueve la raíz con un *rename* (instantáneo); si no (otro volumen, otro sistema de ficheros), copia a la carpeta nueva todas las versiones que el destino guarda (también las de tareas borradas) con el nombre sellado y la huella de cada copia, más `keys/identity.age` y la clave de recuperación si el destino cifra (sin ellas las copias no se podrían abrir desde la carpeta nueva). Un destino con repositorio incremental se rechaza sin tocar nada: `.arka/dedup` no se puede copiar objeto a objeto con los puertos del almacén y mover la raíz dejaría las versiones sin sus fragmentos; el mensaje pide mover la carpeta desde el servidor o crear un destino nuevo. Al terminar, actualiza la ubicación del destino y borra lo antiguo.
- **Eventos**: `DestinationTransferStarted`, `DestinationTransferCompleted { copied, skipped, failed, bytes }`, `DestinationTransferFailed { resumable, reason }`, `DestinationTransferCancelled`, y por cada copia los ya existentes `VersionCopyStored` / `VersionCopyDeleted`; quedan en la actividad (categoría `system`, un resumen por transferencia, no una línea por versión) y un fallo abre la alerta "Destino con error" del destino que lo causó.
- **En la UI**: en el panel y la tarjeta de un destino, **"Transferir a otro destino…"**, y en ⌘K. Asistente: *Destino nuevo* (elegir uno o crearlo, con sus iconos de tipo y velocidad) → *Qué* (Mover o Copiar; todas las tareas o algunas; "Usar el destino nuevo en las tareas", activado por defecto al mover; "Quitar el destino antiguo al terminar") → *Resumen* (versiones, tamaño, tiempo estimado, espacio, avisos de FAT32 o de cifrado, y lo que cambiará en cada tarea). Durante la transferencia, en el esquema, las partículas salen del destino origen hacia el Mac y del Mac al destino nuevo (los dos en *Copiando*), y el dock muestra el trabajo con su barra, velocidad y ETA. Con movimiento reducido, sin partículas.
- **Pruebas**: copiar, mover y reanudar tras un corte a mitad (ninguna copia se pierde y ninguna se borra sin verificar: propiedad con fallos inyectados en cada paso); el cambio de las tareas (principal, copia, destino ya presente); la pasada final; FAT32; cancelar; las dos ramas de `MoveDestinationRoot`; y un e2e de volumen a volumen y de volumen a SFTP.

**Detalle de lo implementado**

- **Dominio** (`domain::storage::transfer`): `DestinationTransfer` con `TransferId`, `TransferMode` (`Move | Copy`), `TransferScope` (`All | Plans`, nunca vacío y sin repeticiones), `retarget_plans`, `remove_source` (solo al mover), los nombres de los dos destinos (para la actividad) y `TransferProgress` (versiones del alcance, copiadas, ya presentes, que no caben, con error, liberadas, bytes). Estados `Queued → Copying → Retargeting → Cleaning → Succeeded | Failed { resumable, reason } | Cancelled`: la **pasada final** corre dentro de `Retargeting` y `Cleaning` solo existe al mover. "Reanudar" (`resume`) vuelve de un fallo reanudable a `Queued` y emite otra vez `DestinationTransferStarted`; cancelar vale en cola, en marcha o en pausa. `DestinationTransferFailed` lleva `culprit` (el destino que lo causó). `BackupVersion` gana `copy_transferred` (registra la copia del destino nuevo solo si su SHA-256 es el de la copia del origen), `is_transferred` (con la misma clave, el SHA-256; con otra, la marca de contenido verificado que deja `copy_resealed`), `hand_over_primary` (la copia del destino nuevo pasa a ser la del principal, origen de las pendientes) y `release_transferred`, que **solo** borra la copia del origen si está verificada en el nuevo (`DomainError::CopyNotTransferred` si no), mueve también las protegidas y nunca suelta la del principal con copias pendientes. `DeletionReason::Transferred { to }` se guarda como `transferred:<uuid>` (`DeletionReason::code`). `PlanTargets::retarget(from, to)` aplica las reglas de las tareas (mismo papel y retención; si ya tenía el nuevo como copia y el origen era el principal, el nuevo pasa a principal). Propiedad `proptest`: con cualquier secuencia de pasos (copias fallidas, huellas distintas, pendientes, cambio de principal), la copia del origen nunca se libera sin la del nuevo verificada.
- **Aplicación** (`application::storage::transfer::DestinationTransferService`): una pasada copia cada copia `Available` del alcance a la misma ruta (en su sitio si el origen es un volumen, `local_file`; si no, descargándola a `staging/<id>`), la escribe con el `DestinationStore` del nuevo y **comprueba el SHA-256 leyéndolo de vuelta** (`DestinationStore::checksum`; los volúmenes lo calculan, los remotos devuelven `None` y valen su subida atómica y su tamaño); una huella distinta borra lo escrito y salta la versión. Un resto de una transferencia interrumpida en la misma ruta (sin copia registrada) se borra antes de copiar. Las versiones ya verificadas en el nuevo cuentan como presentes; las de FAT32 > 4 GB como "no caben"; un error de una versión la salta (se queda en el origen); un destino que desaparece, credenciales o disco lleno **pausan** la transferencia (`Failed { resumable: true }`). Cerrar Arka a mitad la deja pausada (el *runtime* marca así al arrancar las que estaban en marcha) y las de la cola se relanzan. Después: `Retargeting` (las tareas del alcance con `PlanTargets::retarget`, validadas con `check_targets`), pasada final (solo versiones nuevas: una versión que ya pasó por una pasada no se repite), `hand_over_primary` donde el nuevo es el principal, `Cleaning` (al mover) y, si se pidió y nadie lo usa, `RemoveDestination` del origen. Al acabar pide al sincronizador una pasada por los dos destinos (la retención y la cuota que esperaban). El cifrado se trata como se describe arriba: si las claves coinciden se copia tal cual y, si no, se descifra y se vuelve a cifrar (`copy_resealed`).
- **Comandos**: `TransferDestination(fromId, toId, mode, planIds?, retargetPlans, removeSource)` → id (rechaza el mismo sitio —mismo volumen y carpeta, una dentro de otra, o el mismo servidor, protocolo y ruta—, un destino desconectado y `transfer_busy` si otra transferencia usa alguno de los dos; la comprobación y el guardado se serializan en el handler, así que dos peticiones a la vez no encolan dos transferencias sobre los mismos destinos), `ResumeDestinationTransfer(transferId)`, `CancelDestinationTransfer(transferId)` (en marcha: lo para el *runtime* en la siguiente versión; si no, se cancela ya). **Consultas**: `PreviewDestinationTransfer(fromId, toId, mode, planIds?)`, `GetDestinationTransfer(transferId)` y `ListDestinationTransfers(openOnly)` (las 20 más recientes; con `openOnly`, en cola, en marcha o en pausa). `ListDestinations` añade `transferId` a cada destino con una transferencia abierta. Sin velocidades medidas todavía (§6.11.1 no está construida), la duración estimada usa una velocidad supuesta por tipo (10 MB/s si alguno es remoto, 30 MB/s con un pendrive, 100 MB/s entre volúmenes) y se marca como aproximada.
- **Retención en pausa**: `apply_retention` y la cuota no se aplican a un destino con una transferencia en cola o en marcha (`retention_paused`, en la fase `Retention` y en el sincronizador).
- **Concurrencia** (`infrastructure::scheduling::{TransferRunner, TransferHandle, DestinationLocks}`): el sincronizador y las transferencias comparten `DestinationLocks` (un escritor por destino): una entrega se salta un destino ocupado y una transferencia espera a sus dos destinos y los retiene hasta acabar, con la *power assertion*. `TransferHandle` (canal + *tokens* de cancelación) es el `TransferRuntime` del `StorageContext`.
- **`MoveDestinationRoot`**: primero intenta un *rename* de la carpeta entera en el volumen (`DestinationStore::rename_root`, solo `MountedVolumeStore`: misma unidad, destino vacío o inexistente); si no puede (otro sistema de ficheros, un servidor), copia a la nueva carpeta todas las versiones que el destino guarda (también las de tareas borradas), con el nombre sellado y la huella de cada copia, y `keys/identity.age` y la clave de recuperación si el destino cifra; cambia la ubicación y borra lo antiguo. Un destino con versiones incrementales se rechaza antes de copiar nada (`.arka/dedup` no es copiable objeto a objeto con los puertos del almacén). En SFTP/FTP siempre copia (no se implementó el *rename* remoto).
- **Persistencia**: tabla `destination_transfers` (migración `0013`) y los eventos en el outbox. Actividad: un resumen por transferencia (`activity.transfer.started/completed/failed/cancelled`, categoría `system`); las copias liberadas no dejan una línea por versión. Alertas: `DestinationTransferFailed` abre "Destino con error" (aviso si es reanudable, crítica si no) en el destino culpable, y `DestinationTransferCompleted` la resuelve en los dos.
- **IPC y UI**: `transfer_destination`, `resume_destination_transfer`, `cancel_destination_transfer`, `preview_destination_transfer`, `get_destination_transfer`, `list_destination_transfers` y el evento `transfer://progress` (`TransferProgressDto[]`, ≤ 10 Hz). Durante la transferencia, `destination://progress` lleva una muestra para cada uno de los dos destinos: la línea del origen dibuja las partículas **hacia el Mac** (pista invertida) y la del nuevo, desde el Mac. Asistente `TransferWizard` (Destino nuevo → Qué → Resumen) desde el panel y la tarjeta de un destino y desde ⌘K; el dock muestra cada transferencia abierta (`TransferRow`) con su barra, velocidad, ETA y Cancelar o Reanudar, y el panel del destino una sección con su estado.

### 6.11.3 Espacio máximo por destino

> Responde a: *este disco lo comparto con otras cosas: Arka no puede ocupar más de 500 GB.*

```rust
pub struct DestinationQuota {
    max: ByteSize,                 // ≥ 1 GB
    when_full: QuotaPolicy,
    warn_at_percent: u8,           // aviso al llegar a este % de la cuota (por defecto 90)
}
pub enum QuotaPolicy {
    FreeOldest,                    // por defecto: libera las copias más antiguas de este destino que la retención permita
    StopAndWarn,                   // no borra nada fuera de la retención: deja de guardar aquí y avisa
}
```

- **Qué cuenta**: lo que ocupan las copias de Arka en ese destino (`stored_size` de sus copias `Available` y `Corrupt`, más sus `.sha256` e índices de al lado), **no** el resto del disco. Lo que no es de Arka nunca se toca. Vale para cualquier tipo de destino (volúmenes, SFTP, FTP y, en S3, sustituye a la "cuota que fije el usuario" de §10.9). Es **opcional**: sin cuota, el límite es el espacio libre real.
- **Es una forma de retención** (§7.4), no un borrado aparte: se aplica en la fase `Retention` (y en el sincronizador tras entregar copias pendientes), **después** de que la nueva copia esté guardada y verificada. Por eso, durante una entrega, lo ocupado puede superar la cuota como mucho en el tamaño de esa versión: Arka **nunca borra una copia para hacer sitio antes de tener la nueva verificada**. Si el disco físico no tiene sitio ni para eso, se aplica lo de siempre (`InsufficientSpace`, §10.9).
- **`FreeOldest`** (servicio de dominio puro `DestinationQuotaEvaluator`): tras la retención normal de cada tarea en ese destino, si lo ocupado sigue por encima de la cuota, borra primero las copias zip **corruptas** (no las incrementales: un paquete dañado estropea muchos árboles a la vez, se reparan volviendo a escribir sus fragmentos, §10.8, y cada una libera poco; siguen las reglas de cualquier otra) (ocupan espacio y no sirven para restaurar; una copia corrupta no cuenta como «la más reciente correcta» ni como `min_keep`) y después las **más antiguas de ese destino**, sean de la tarea que sean, hasta quedar por debajo, sin tocar nunca: las protegidas (`pinned`), la más reciente correcta de cada tarea, las que dejarían a una tarea por debajo de su `min_keep` en ese destino, ni la copia del principal con copias pendientes en otro destino (§7.4). Las borradas quedan `Deleted { reason: Retention { rule: "espacio máximo del destino" } }` y en la actividad, como cualquier retención. Si con todo eso no se puede volver a la cuota, se emite `DestinationQuotaExceeded` (alerta de aviso, §10.10) y se sigue funcionando.
- **`StopAndWarn`**: la retención normal sigue igual, pero no borra nada más. Antes de guardar (en `Preparing` para el principal, y en `Storing` o el sincronizador para una copia) se comprueba si la nueva versión cabe en lo que queda de cuota: si es el **principal** y no cabe, la ejecución falla en `Preparing` con un mensaje accionable ("*Backup SSD* ha llegado a su espacio máximo (500 GB): sube el límite o revisa la retención"); si es una **copia**, queda `Failed { QuotaReached }` y abre la alerta. Nada se borra por la cuota.
- **Comprobación previa con `FreeOldest`**: en `Preparing`, si ni liberando todo lo que se puede liberar cabría la nueva versión (las protegidas y mínimas ya llenan la cuota), el principal falla igual que con `StopAndWarn` en vez de guardar y quedarse por encima.
- **Avisos y espacio** (§10.9): el nivel del destino se calcula con el **menor** de los dos: el espacio libre real y lo que queda de cuota. Al pasar `warn_at_percent` el destino está en `Low` ("Usando 462 de 500 GB"), al llenarla en `Critical`, y "la próxima copia no cabe" tiene en cuenta la cuota (con `FreeOldest`, solo si no cabría ni liberando).
- **Bajar el límite** por debajo de lo que ya ocupa: el editor muestra la vista previa (`PreviewDestinationQuota`) de qué copias se liberarían (con `FreeOldest`) o qué tareas dejarían de poder guardar (con `StopAndWarn`) y pide confirmación; con `FreeOldest` lo aplica en ese momento a través del sincronizador (si el destino está conectado; si no, al volver).
- **Comandos y eventos**: `SetDestinationQuota(destination, quota?)` (`None` la quita) → `DestinationQuotaChanged { from, to }` (auditoría de configuración); `DestinationQuotaExceeded { used, max }` y `DestinationQuotaRestored`.
- **En la UI**: en el asistente de alta y en la edición de un destino, "**Limitar el espacio que usa Arka aquí**", con un deslizador sobre una barra del disco (lo que ocupa Arka, lo que ocupa el resto, el libre y la marca del límite), un campo en GB, la política ("Liberar las copias más antiguas" o "Dejar de guardar y avisarme") y la estimación "caben ~38 versiones de *shop*". En el nodo del esquema y en la tarjeta, el anillo pasa a mostrar **lo ocupado frente a la cuota** (con la marca del aviso) y el texto "462 / 500 GB"; el *tooltip* añade el espacio real del disco. En el paso *Destinos* del asistente de tareas, un destino con cuota muestra "quedan 38 GB de 500 GB".
- **Pruebas** (`proptest` sobre el evaluador): nunca borra protegidas, la más reciente correcta de una tarea ni la copia de un principal con pendientes; nunca deja una tarea por debajo de `min_keep`; si devuelve borrados, tras ellos lo ocupado ≤ cuota o informa del exceso; con `StopAndWarn` nunca borra. Además: la cuota no se aplica tras una ejecución fallida, la entrega que la supera temporalmente, bajar el límite con vista previa, y un e2e con un volumen y un destino SFTP.

**Detalle de lo implementado**

- **Dominio**: `storage::DestinationQuota { max ≥ 1 GB, when_full: QuotaPolicy, warn_at_percent 1..=100 }` (por defecto `FreeOldest` y 90 %) en el agregado `Destination` (`set_quota` → `DestinationQuotaChanged { from, to }`) con el estado `quota_exceeded`, que mantiene `observe_quota_usage(used, refused)`: emite `DestinationQuotaExceeded { used, max }` al pasarse (o al rechazar una copia con `StopAndWarn`) y `DestinationQuotaRestored` al volver por debajo; quitar la cuota limpia el estado. Servicio puro `DestinationQuotaEvaluator`: `usage` (copias `Available` y `Corrupt` de las versiones no borradas), `evaluate` (con `FreeOldest`, primero las copias zip corruptas y después las más antiguas del destino —de cualquier tarea— hasta quedar bajo el máximo, sin tocar las protegidas, la más reciente disponible de cada tarea, las que dejarían a una tarea bajo su `min_keep` allí ni la copia del principal con pendientes; con `StopAndWarn`, nunca nada), `fits` (si una versión nueva cabe: en lo que queda, o liberando todo lo posible con `FreeOldest`) y `floor` (lo que quedaría liberando todo lo permitido). `RetentionRule::DestinationQuota` (`retention:destination_quota`, "espacio máximo del destino" en la actividad). Propiedades `proptest` del evaluador: nunca libera protegidas, la más reciente de una tarea ni la del principal con pendientes, nunca baja de `min_keep`, `StopAndWarn` nunca libera y `exceeded` ⇔ lo que queda supera el máximo.
- **Dónde se aplica**: en la fase `Retention`, después de la retención de cada tarea en cada destino conectado (`enforce_quota`), y en el sincronizador tras sus entregas y su retención, por lo que lo ocupado puede pasarse como mucho una versión durante una entrega; nunca tras una ejecución fallida (la retención no corre). En `Preparing`, si el principal tiene cuota, la próxima versión se estima con la media de las 5 últimas × 1,2 (o la estimación de la fase) y, si no cabe (con `FreeOldest`, ni liberando todo), la ejecución falla con `QuotaReached` y el mensaje "*X* ha llegado a su espacio máximo (500 GB): sube el límite o revisa la retención". En `Storing` y el sincronizador, una copia a un destino `StopAndWarn` que no cabe queda `Failed { code: "quota_reached" }` (alerta "Copia a un destino fallida") y marca el destino como lleno. Las copias de `FreeOldest` siempre se entregan y la cuota libera después.
- **Espacio** (§10.9): `SpaceMeasurer` sustituye la lectura de un destino con cuota (también *Este Mac*) por `total = máximo` y `libre = máximo − ocupado` cuando es más estricta que el disco; con `FreeOldest`, "ocupado" es `floor`, así que "la próxima copia no cabe" solo salta si no cabría ni liberando. `ListDestinations` combina además el nivel del disco con el de la cuota (`low` desde `warn_at_percent`, `critical` llena o rechazada): ese es el nivel del anillo, de la tarjeta y de la línea. Los umbrales de la alerta de poco espacio siguen siendo los de §10.9 aplicados sobre el máximo.
- **Alerta nueva** `destinationQuota` (aviso, §10.10): la abre `DestinationQuotaExceeded` y la resuelven `DestinationQuotaRestored`, quitar la cuota o quitar el destino.
- **Comando** `SetDestinationQuota(destinationId, quota?)`: guarda, recalcula si está por encima (eventos) y, con `FreeOldest`, pide una pasada del sincronizador, que libera en ese momento si el destino está conectado (si no, al volver). **Consulta** `PreviewDestinationQuota(destinationId, quota)` → `QuotaPreviewDto`: ocupado, máximo, disco, las copias que se liberarían y sus bytes, si seguiría por encima, las tareas que no podrían guardar su próxima copia (`StopAndWarn`) y, por tarea, su media y cuántas versiones caben.
- **Persistencia**: columnas `destinations.quota_json` y `destinations.quota_exceeded` (migración `0013`).
- **UI**: `QuotaEditor` (interruptor "Limitar el espacio que usa Arka aquí", barra del disco con lo de Arka, el resto, el libre y la marca del límite, deslizador y campo en GB, política y la vista previa con "caben ~38 versiones de *shop*") en el resumen del asistente de alta y en el diálogo "Espacio máximo" del panel, que pide confirmación si el límite liberaría copias o bloquearía tareas. El anillo del nodo, la tarjeta y el panel muestra lo ocupado frente al máximo con la marca del aviso y el texto "462 / 500 GB"; el *tooltip* añade el espacio real del disco. El paso *Destinos* del asistente de tareas muestra "quedan 38 GB de 500 GB" junto a cada destino con máximo (en rojo si está lleno).

**Con repositorios deduplicados** (ADR-013 punto 5, §7.5):

- **Qué cuenta**: el espacio **físico** del repositorio deduplicado (paquetes, segmentos y árboles), una sola vez aunque lo compartan varias tareas, más las copias zip. La basura pendiente de compactar cuenta hasta que la compactación la borra.
- **`FreeOldest`**: `DestinationQuotaEvaluator::evaluate` recibe un `&dyn SharedSpace` (puro, construido por la aplicación desde la caché del índice) en lugar de sumar `stored_size`. Simula los borrados de uno en uno, del más antiguo al más nuevo, y cada borrado libera solo lo **exclusivo** que queda tras los anteriores; con zip, lo exclusivo de una copia es su `stored_size`, así que el comportamiento de hoy no cambia. Las salvaguardas son las mismas. Si borra algo en un destino con repositorio deduplicado, pide una **compactación inmediata** (con rehecho de paquetes si el destino está desbloqueado o en claro). La aplicación parte del uso que deja el planificador (`decision.used_after`, que ya descuenta la basura y los árboles que libera la compactación) y solo suma lo que no se pudo borrar: un fallo al borrar una copia no inventa un `DestinationQuotaExceeded`.
- **`fits` y `floor`** usan lo mismo; la próxima versión incremental se estima con la media de sus `new_stored_bytes` × 1,2 (con un mínimo de 64 MiB por el árbol y el último paquete).
- **Propiedades adicionales** (`proptest`): con fragmentos compartidos, lo liberado por `evaluate` es exactamente lo exclusivo del conjunto elegido (nunca la suma de lo atribuido); y si devuelve borrados, tras compactar lo físico queda ≤ cuota o informa del exceso. Un borrado que no libera nada por sí solo (sus fragmentos los usa una versión más nueva) se permite, porque puede hacer exclusivos los de otra.
- *Implementado*: en vez de cambiar la firma de `evaluate`, `fits` y `floor`, el evaluador tiene sus variantes `evaluate_shared`, `fits_shared`, `floor_shared` y `usage_shared`, que reciben el `&dyn SharedSpace`; las de siempre no cambian (una copia incremental sin repositorio cuenta su `stored_size`). Una versión cuenta como compartida si es `Dedup` y su árbol está en el repositorio. `QuotaDecision.compact` dice que hay que pedir la compactación inmediata: se activa al liberar alguna versión incremental y también cuando el repositorio tiene basura, porque la compactación que la cuota pide la borra (por eso `used_after` ya la descuenta). Con `StopAndWarn` no se pide nada.

### 6.12 Agregado `RestoreJob` (contexto *Restore*)

Una restauración es un **trabajo** con uno o varios **elementos**. Restaurar BD y ficheros "a la vez" es un único trabajo con dos elementos.

```rust
pub struct RestoreJob {
    id: RestoreId,                         // UUID v7
    items: Vec<RestoreItem>,               // al menos uno
    point_in_time: Option<DateTime<Utc>>,  // si se eligió "restaurar el servidor a un momento"
    safety_backup: SafetyBackup,           // Off | Before { runs: Vec<RunId>, versions: Vec<VersionId> }
    state: RestoreState,                   // Queued → Running → Succeeded | PartiallySucceeded | Failed | Cancelled
    cancel_requested: bool,
    created_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
}

pub struct RestoreItem {
    id: RestoreItemId,
    version: VersionId,                    // qué versión se restaura (de cualquier tarea)
    version_kind: SourceKind,              // BD o ficheros
    version_plan: PlanId,                  // la tarea que la produjo
    target: RestoreTarget,
    resource_plan: Option<PlanId>,         // la tarea del recurso de destino: copia previa y línea "Restaurando"
    state: ItemState,                      // Pending | Running(phase) | Succeeded | Failed(err) | Skipped | Cancelled
    phases: Vec<RestorePhaseRecord>,
    warnings: u32,
    outcome: ItemOutcome,                  // filas o ficheros restaurados, bytes y saltados por conflicto
}

pub enum RestoreTarget {
    Database {
        server: ServerId, access: AccessKind, database: DbName,
        mode: DbRestoreMode,               // CreateNew | ReplaceExisting { confirmed_name: DbName }
        tables: TableFilter,               // All | Only(Vec<TableName>)
    },
    LocalFolder { path: RemotePath, conflict: ConflictPolicy, subset: Vec<Glob> },   // ruta absoluta (en Windows, la forma /C:/…)
    ServerFiles { server: ServerId, access: AccessKind, root: RemotePath, conflict: ConflictPolicy, subset: Vec<Glob> },
}
pub enum ConflictPolicy { Skip, Overwrite, KeepBoth }   // KeepBoth: "informe (restaurado 2026-11-26).pdf" (servicio keep_both_name)
```

- **Invariantes** (`RestoreJob::queue`, que recibe la versión, el servidor de destino y la tarea del recurso de cada elemento):
  - una versión `Deleted`, `Missing` o `Corrupt` no se puede restaurar;
  - el tipo de la versión debe ser compatible con el destino (BD → `Database`; ficheros → `LocalFolder` o `ServerFiles`);
  - `ReplaceExisting` exige `confirmed_name == database`: el usuario lo ha **escrito** en la UI;
  - dos elementos no pueden escribir en el mismo destino (misma BD, o rutas que se solapan; una carpeta de este equipo y un acceso `Local` son la misma máquina);
  - el acceso del destino debe existir en el servidor.
- **Un destino, un trabajo**: `StartRestore` rechaza (`restore_target_busy`) un elemento cuyo destino se solapa, con la misma regla, con el de un elemento todavía pendiente o en curso de **otro** trabajo activo (`Queued` o `Running`). La comprobación y el guardado del trabajo van serializados, así que dos peticiones a la vez no pasan las dos. `PreviewRestore` lo avisa antes en el elemento (`errors.conflict.restoreTargetBusy`).
- **Copia previa**: si algún elemento reemplaza una BD o sobrescribe ficheros (`Overwrite`) **de un recurso que tiene tarea**, `SafetyBackup::Before` está activado por defecto (`Skip`, `KeepBoth` y `CreateNew` no destruyen nada y no la necesitan). Antes de tocar nada, el trabajo lanza `RunPlanNow` de esas tareas (o se une a la copia que ya esté en curso), espera a que terminen y continúa solo si han ido bien. Solo cuentan los elementos **vivos**: uno que falló en `Preparing` o se saltó no se va a escribir, así que no dispara una copia "pre-restauración" de su tarea. Esas versiones quedan **protegidas** (`pinned`), se guardan en `SafetyBackup::Before.versions` (el botón "Deshacer") y el registro de actividad las anota como "antes de restaurar" (evento `RestoreSafetyBackupTaken`).
- **Orden de los elementos**: en el mismo servidor se ejecutan uno detrás de otro (primero la BD y después los ficheros); en servidores distintos, en paralelo. Un fallo no detiene los demás elementos: el trabajo termina como `PartiallySucceeded` y muestra qué falló. Un elemento no puede acabar `Succeeded` sin `Verifying`, `Restoring` y `Validating` completadas. `Skipped` es un elemento que no llegó a empezar porque se canceló el trabajo; `Cancelled`, uno interrumpido.
- **Eventos**: `RestoreQueued`, `RestoreStarted`, `RestoreItemStarted`, `RestoreItemPhaseStarted`, `RestoreItemPhaseCompleted`, `RestoreSafetyBackupTaken`, `RestoreItemSucceeded`, `RestoreItemFailed`, `RestoreSucceeded`, `RestorePartiallySucceeded`, `RestoreFailed` y `RestoreCancelled`. Viajan como `DomainEvent::Restore(RestoreEvent)` y aparecen en el registro de actividad (categoría `restore`; las fases solo en el log del trabajo).
- **Servicio de dominio `PointInTimeResolver`** (puro): dados un instante `t` y las versiones de cada recurso de un servidor (`Lane { resource, versions: [VersionPoint { id, created_at, restorable }] }`), elige para cada uno **la última versión restaurable con `created_at ≤ t`** (en empate, la de mayor id) y calcula la separación entre ellas. Si supera 1 h (`Resolution::warns`), la UI avisa: "La BD es de las 03:15 y los ficheros de las 04:00".

### 6.14 Git en los servidores (contexto *SourceControl*)

Arka puede mostrar y operar los repositorios Git que viven en los servidores (por ejemplo `/var/www/shop`), junto a sus copias.

```rust
pub struct GitRepository {            // agregado pequeño: lo que Arka sabe de un repositorio
    id: GitRepoId,
    server: ServerId,
    access: AccessKind,               // por dónde se llega: Sftp/Ssh (comandos) o Ftp/Local
    path: RemotePath,                 // carpeta de trabajo (la que contiene .git)
    mode: GitMode,                    // Commands (SSH o local) | ReadOnly (solo ficheros: FTP)
    detected_at: DateTime<Utc>,
    pinned: bool,                     // añadido a mano o fijado por el usuario
}
pub enum GitOperation { Fetch, Pull { strategy: PullStrategy }, Checkout { branch: String },
                        ForceCheckout { branch: String }, ResetHard { to: CommitRef } }
pub enum PullStrategy { FastForwardOnly, Merge, Rebase }
```

- **Detección**: al probar un acceso o al abrir el panel de un servidor, Arka busca carpetas `.git` en las raíces de sus tareas de ficheros y en rutas típicas (`/var/www`, `/srv`, `/home/*`, `~`), con una profundidad máxima de 4 y un límite de tiempo. El usuario también puede **añadir una ruta a mano**. El estado (rama, cambios…) es **lectura en vivo**: no se guarda en el dominio, que solo recuerda dónde están los repositorios.
- **Dos modos** según el acceso:
  - **Commands** (SFTP o SSH con ejecución de comandos, o servidor local): se ejecuta `git` en el servidor con comandos fijos y argumentos escapados (sin *shell* interpolada): `status --porcelain=v2 --branch`, `log` con formato propio, `for-each-ref`, `fetch`, `pull`, `checkout`… Muestra los cambios reales del árbol de trabajo, los commits por delante y por detrás del remoto, y permite operar.
  - **ReadOnly** (FTP, o SSH sin permiso para ejecutar): se descargan **solo los metadatos** de `.git` (`HEAD`, `refs/`, `packed-refs`, `logs/`, `config`, `index` y los objetos necesarios, con caché incremental) y se leen con [`gix`](https://github.com/GitoxideLabs/gitoxide) en local. Muestra la rama actual, el commit, las ramas, las etiquetas, el grafo y los **cambios probables**: compara el tamaño y la fecha del índice (`.git/index`) con el listado remoto, igual que hace `git status` con su comprobación rápida. La UI lo marca como **"solo lectura"** y no ofrece operaciones.
- **Operaciones** (solo en modo Commands) y sus garantías:
  - `Pull` usa por defecto `--ff-only`; *merge* o *rebase* se eligen explícitamente.
  - Las operaciones **destructivas** (`ForceCheckout`, `ResetHard`, o `Checkout` con cambios locales) exigen confirmación con el **resumen de lo que se perderá** (ficheros modificados o sin seguimiento y commits que dejarán de estar en la rama). Ofrecen una **copia previa** activada por defecto: `RunPlanNow` de la tarea de ficheros que cubre esa ruta, o un `git stash` si no hay tarea.
  - Nunca se ejecuta más de una operación a la vez en el mismo repositorio. Se respeta el semáforo por servidor, así que nunca coincide con una copia o una restauración de ese servidor.
  - Las credenciales del remoto (GitHub, GitLab…) son **las del propio servidor** (sus claves SSH o su *credential helper*): Arka no las pide ni las guarda.
- **Eventos**: `GitRepositoryDetected`, `GitRepositoryAdded`, `GitRepositoryRemoved` y `GitOperationPerformed{op, from_commit, to_commit, outcome}`, todos en la actividad (categoría `git`) para tener auditoría.

**Detalle de lo implementado** (`domain::source_control`, `application::source_control`, `engines::{ssh_exec, git_cli, git_readonly}`, `infrastructure::source_control`, migración `0008`)

- **Valores**: `BranchName` aplica las reglas de `git check-ref-format` que importan para la seguridad (nada que empiece por `-`, sin `..`, `@{`, espacios ni `~^:?*[\`, componentes que no empiezan por `.` ni acaban en `.lock`); `CommitId` es hexadecimal de 7 a 64 caracteres; `CommitRef` es un commit o un ref válido. `GitMode::for_access`: FTP siempre `ReadOnly`; SFTP y este equipo, `Commands` solo si la sonda encontró `git`.
- **Capacidad del acceso** (`git_capabilities`): `ProbeExecCapability` ejecuta `git --version` por `exec`. Un `exec` rechazado (cuenta `internal-sftp`) es `can_exec: false`; sin `git` en el servidor, `can_exec: true` y sin versión. La IPC la lanza en segundo plano tras un `TestAccess` correcto de SFTP o local, y `DetectGitRepositories` la repite siempre (los repositorios de ese acceso siguen el modo nuevo, sin evento).
- **Detección**: raíces de las tareas de ficheros (no la raíz `/`), `/var/www`, `/srv`, `/home` y, solo por SSH, `~` (en *Este Mac* sería todo el directorio del usuario); sin raíces anidadas; `find … -maxdepth 5` saltando `node_modules` y `vendor`, con 20 s como máximo. En solo lectura, el mismo recorrido con el listado del acceso. Una detección nunca olvida un repositorio.
- **Comandos de git**: `git --no-pager -c color.ui=false -c core.fsmonitor=false -C <repo> …` con formatos de máquina (`status --porcelain=v2 -z`, `log --all --exclude=refs/stash --date-order -z`, `for-each-ref` con los *tags* pelados, `diff-tree --numstat/--name-status -z` contra el primer padre). Lecturas con 30 s y operaciones de red con 5 min. **No** se salta `safe.directory`: un repositorio de otro usuario da `PermissionDenied` con el motivo (si no, la configuración del repositorio podría ejecutar programas con el usuario de Arka).
- **Solo lectura**: espejo incremental en `<caché>/git/<servidor>/<hash de la ruta>/.git` con un manifiesto (`.arka-mirror.json`): los objetos se bajan una vez; `HEAD`, refs, `config`, `packed-refs` e `index` cuando cambian tamaño o fecha; nunca `hooks/`, `lfs/`, `modules/`, `logs/`, `info/`, `worktrees/`, *locks* ni *alternates*. Primero los objetos y después las refs; un espejo de menos de 5 s no se vuelve a listar; 2 GB como máximo. `gix` (sin red, sin *worktree*) lee rama, *upstream*, *ahead/behind*, el grafo (`DateOrder`, el mismo orden que `git log --date-order`) y un commit por su id completo (sin ficheros). Los **cambios probables** comparan el índice con el listado remoto: tamaño distinto o fecha distinta con la precisión del listado (segundos; minutos o días con `LIST` de FTP) es *modificado*; ausente, *borrado*. Los ficheros sin seguimiento no se adivinan (harían falta las reglas de `.gitignore`).
- **Operaciones** (`RunGitOperation`, fuera de la transacción): candado por repositorio (`git_busy`), impacto recalculado en el servidor, confirmación del dominio (`GitOperation::authorize`: la rama de destino en un checkout, la actual en un *reset*, `HEAD` si está separado), copia previa **sin** plaza del servidor (la copia la necesita) y después la operación **con** la plaza del ejecutor. La copia previa espera a la ejecución, la protege (`pinned`) y, si falla, no toca nada; sin tarea que cubra la ruta, `git stash push --include-untracked -m "arka: antes de <op>"`. Éxito o fallo, `GitOperationPerformed` (con la copia previa) queda en la actividad.

## 7. Retención de versiones

### 7.1 Política

```rust
pub struct RetentionPolicy {
    keep_last: Option<NonZeroU32>,      // "Mantener las últimas N copias"
    keep_within: Option<Days>,          // "Mantener todas las de los últimos D días"
    gfs: Option<Gfs>,                   // abuelo-padre-hijo
    max_total_size: Option<ByteSize>,   // "No ocupar más de X GB para esta tarea"
    min_keep: NonZeroU32,               // salvaguarda: nunca quedan menos de N (por defecto 1)
}

pub struct Gfs { daily: u32, weekly: u32, monthly: u32, yearly: u32 }
```

### 7.2 Semántica (`RetentionEvaluator`)

1. Si no hay ninguna regla `keep_*` ni `gfs` definida, **se conserva todo**.
2. Una versión **se conserva** si cumple al menos una de estas condiciones:
   - está protegida (`pinned`);
   - está entre las `keep_last` más recientes;
   - tiene menos de `keep_within` días;
   - es la más reciente de su día, semana (ISO), mes o año dentro de los cupos GFS. Los días, semanas, meses y años se cuentan en la **zona horaria local** del Mac (la misma en la que dispara el planificador): una copia a las 00:30 pertenece al día en que se hizo según el reloj del usuario.
3. El resto se marca para borrar.
4. Si `max_total_size` se supera con las que quedan, se borran las más antiguas no protegidas hasta cumplirlo, **sin bajar nunca de `min_keep`**. Si aun así no se cumple, se emite el aviso `RetentionQuotaExceeded`, que la UI muestra en ámbar.
5. **La retención solo se ejecuta tras una ejecución correcta.** Una tarea que falla diez veces seguidas no borra nada.
6. La versión que se acaba de crear nunca se borra en su propia ejecución.

Pruebas con `proptest`: para cualquier conjunto de versiones y política, se cumple que las protegidas no se borran nunca, que el número conservado es ≥ `min_keep` y que la última correcta se conserva siempre.

### 7.3 Presets en la UI

| Preset | Configuración |
|---|---|
| **Básico** | Mantener las últimas **7** copias |
| **Recomendado** | 7 diarias, 4 semanales, 6 mensuales y 1 anual |
| **Espacio limitado** | Últimas 5 + máximo 20 GB |
| **Todo** | No borrar nunca |
| **Personalizado** | Editor completo |

El asistente muestra una **previsualización**: una línea temporal simulada de 90 días con puntos para las copias que se conservarían y puntos atenuados para las que se borrarían, junto al espacio estimado.

### 7.4 Retención por destino

- Cada destino de una tarea (`PlanTarget`) puede tener **su propia política** o heredar la de la tarea. Ejemplo: 7 copias en *Este Mac*, las 4 últimas en el pendrive y GFS en R2.
- El `RetentionEvaluator` no cambia: se aplica a cada par (tarea, destino) con las copias de ese destino, y las reglas de §7.2 se cumplen en cada uno, incluida la de no ejecutarse tras un fallo.
- La copia del **principal** no se borra mientras esa versión tenga copias **pendientes** en otro destino, porque es su origen. Tampoco la **única copia disponible** de una versión con copias pendientes, sea cual sea su papel: al reparar la del principal (§10.8), el origen es otra copia.
- En un destino **desconectado**, la retención queda pendiente y la aplica el sincronizador al volver (§10.6).
- Un destino puede tener además un **espacio máximo** (§6.11.3): con `FreeOldest`, tras la retención de cada tarea se liberan las copias más antiguas del destino, de cualquier tarea, hasta volver a la cuota, con las mismas salvaguardas.
- Proteger una versión (`pinned`) la protege en **todos** los destinos.
- Propiedades adicionales con `proptest`: ninguna copia pendiente se queda sin origen y la retención nunca deja un destino por debajo de `min_keep` copias disponibles.

### 7.5 Retención de versiones incrementales y compactación

> ADR-013 punto 5. Detalle de la compactación en §10.16.

- **Las reglas no cambian**: el `RetentionEvaluator` decide igual qué versiones de cada (tarea, destino) se borran, sean zip o incrementales, con las protegidas, `min_keep`, la más reciente correcta, las pendientes y "nunca tras un fallo".
- **Borrar una versión incremental** en un destino es borrar su árbol y su `.sha256`; la copia pasa a `Deleted` con el motivo de siempre. Ningún otro árbol depende de él: cada versión nombra **todos** sus fragmentos, así que borrar la versión de en medio nunca rompe las siguientes (a diferencia de los incrementales encadenados).
- **El espacio no vuelve hasta la compactación**: los fragmentos que solo usaba esa versión pasan a ser **basura** del repositorio. Tras `Retention`, la ejecución (o el sincronizador) pide una compactación si la basura estimada supera el mayor de **5 %** del físico o **256 MiB** y la última fue hace más de **24 h** en volúmenes o **7 días** en remotos; la cuota la pide al momento.
- **Espacio de una tarea** en un destino (`SharedSpace`):
  - **atribuido** = `Σ` del tamaño guardado de cada fragmento que usa alguna de sus versiones ÷ número de tareas que lo usan, más sus árboles. Las tareas suman el físico menos la basura;
  - **exclusivo** de un conjunto de versiones = lo que liberaría borrarlas (fragmentos que nadie más usa), calculado a demanda con los recuentos de referencias de la caché;
  - el registro muestra de cada versión sus **bytes nuevos** (lo que añadió) y su tamaño **lógico**.
- `PreviewRetention` (§7.3) estima el espacio de una tarea incremental con sus bytes nuevos medios por versión, no con su tamaño lógico.

---

## 8. Registro

El registro tiene dos vistas, y ambas se pueden filtrar, buscar y exportar (CSV/JSON).

### 8.1 Registro de copias (catálogo de versiones)

Una fila por versión, también las borradas, que conservan su histórico:

| Campo | Ejemplo |
|---|---|
| Fecha | 26/11/2026 03:15 |
| Servidor · Tarea | web-01 · shop (MySQL) |
| Tipo | Base de datos / Ficheros |
| Tamaño original → comprimido | 1,38 GB → 212 MB (**85 %** ahorro) |
| Duración | 2 min 31 s |
| Contenido | 42 tablas · 1,8 M filas / 18.240 ficheros |
| SHA-256 | `9f2c…e41a` (copiar) |
| Copias | Este Mac ✓ · Pendrive azul ⏳ pendiente · R2 offsite 🔒 ✓ (cada una con su ruta; en los volúmenes, Mostrar en Finder) |
| Estado | 🟢 Disponible · 📌 Protegida · ⚪ Eliminada (retención: "últimas 7") · 🔴 Corrupta |
| Origen | Programada / Manual / Reintento |
| Modo | Copia completa (zip) / **incremental · 120 MB nuevos de 4,2 GB** (ADR-013: bytes nuevos guardados frente al tamaño lógico; *tooltip* con ficheros leídos y reutilizados) |

Acciones: proteger o desproteger, verificar ahora, **reparar** (si alguna de sus copias no se encuentra, está dañada o no se pudo entregar, §10.8), mostrar en Finder, entregar ahora las copias pendientes, restaurar (fase 3) y eliminar; en una versión incremental, además, **Exportar como zip…** (`ExportVersionAsZip`).

### 8.2 Registro de actividad

Es el diario cronológico de todo lo que ocurre:

- **Ejecuciones**: inicio, fases con su duración, resultado y errores con un mensaje accionable.
- **Retención**: "Eliminada `2026-11-19_031500.zip` (212 MB) · regla: últimas 7".
- **Salud**: "web-01 sin conexión (timeout 10 s)" y "web-01 vuelve a estar en línea".
- **Contenedores**: "`shop-db` (web-01) se ha detenido: código 137, sin memoria (OOM)", "`api` lleva 4 reinicios en 10 min" y "Docker de web-01 no responde". Las métricas no se registran. **Acciones** (categoría `containers`): "`shop-db` (web-01) reiniciado desde Arka", "No se pudo dejar `api` (web-01) parado: …" y "Logs de `shop-db` (web-01) abiertos desde Arka" (nunca su contenido).
- **Destinos**: "Pendrive azul conectado: entregando 3 copias pendientes", "R2 offsite: credenciales rechazadas", "El pendrive usa FAT32: la versión de 6,2 GB no cabe en un fichero" y "Contraseña de cifrado cambiada en *Disco externo*".
- **Ficheros** (explorador, §14.12): "Subido a web-01: /var/www/img (1,2 MB, 3 ficheros)", "Eliminado en web-01: /var/www/cache (240 ficheros y 12 carpetas, 1,2 GB)", "Renombrado…" y "Editado…": ruta y tamaño, nunca el contenido.
- **Auditoría de configuración**: tarea creada, editada, activada o desactivada; servidor añadido; cambio de retención (con el valor anterior y el nuevo).
- **Sistema**: inicio y cierre de la app, poco espacio en el repositorio, misfires recuperados.

Además, cada ejecución escribe su log detallado en `~/Library/Logs/Arka/runs/<run_id>.log` (una línea `fecha⇥NIVEL⇥mensaje` por evento: el pipeline abre el *span* `backup_run{run_id}` y un *layer* de `tracing` de la app vuelca a ese fichero los eventos de los crates de Arka), enlazado desde la actividad y leído por `GetRunDetail`. La retención de estos logs es configurable (por defecto 90 días).

---

## 9. CQRS: comandos, consultas y proyecciones

### 9.1 Buses

```rust
#[async_trait]
pub trait CommandHandler<C: Command>: Send + Sync {
    async fn handle(&self, cmd: C) -> Result<C::Output, AppError>;
}
#[async_trait]
pub trait QueryHandler<Q: Query>: Send + Sync {
    async fn handle(&self, q: Q) -> Result<Q::Output, AppError>;
}
```

- Registros tipados (`TypeId → handler`) con middlewares `tracing` → `validation` → `transaction` (solo comandos) → handler.
- Los comandos mutan y devuelven, como mucho, un ID. Las consultas nunca mutan. Hay un handler por fichero.

### 9.2 Comandos

| Contexto | Comandos |
|---|---|
| Inventory | `RegisterServer` (con `group?`), `UpdateServer`, `AddAccess`, `RemoveAccess`, `RemoveServer`, `TestAccess`, `TestTunnel` ("Probar SSH": solo el túnel de una BD, su latencia y su huella), `TrustHostKey`, `CreateServerGroup`, `RenameServerGroup`, `ReorderServerGroups`, `DeleteServerGroup`, `MoveServerToGroup`, `SetServerAppearance`, `SetServerGroupAppearance` (recolorear un grupo es un caso de este), `UploadImage` · consulta `GetImage` (§6.10.1) |
| Tasks (por grupo) | `RunServerGroupNow(group)` (lanza `RunPlanNow` de cada tarea habilitada; las que ya corren quedan `Skipped`), `EnableServerGroupPlans(group)` / `DisableServerGroupPlans(group)` |
| Tasks | `CreatePlan`, `UpdatePlan`, `ChangeRetention`, `ChangePlanTargets`, `EnablePlan`, `DisablePlan`, `DuplicatePlan`, `DeletePlan`. `UpdatePlan` cambia también el modo de copia (`PlanFormatChanged`, §6.3.3); `RequestFullRead(plan)` hace que la próxima copia incremental lea todos los ficheros (ADR-013) |
| Execution | `RunPlanNow`, `CancelRun`, `RetryRun` |
| Catalog | `PinVersion`, `UnpinVersion`, `DeleteVersion`, `VerifyVersion` (devuelve el resultado: `VersionIntegrityDto`), `RepairVersion` ("Reparar" una versión con copias que no se encuentran o dañadas, §10.8; devuelve `VersionRepairDto`), `StartVerification` ("Verificar todo ahora", en segundo plano), `RebuildCatalog` (§10.8), `ExportCatalog`, `ExportVersionAsZip(version, folder)` (una versión incremental como zip normal en una carpeta de este equipo, §16.4) |
| Restore | `StartRestore(items, safety_backup)` (un trabajo con uno o varios elementos; pide la contraseña si alguna versión elegida está cifrada), `CancelRestore` |
| Explorador de ficheros (§14.12) | `CreateRemoteFolder`, `RenameRemotePath`, `DeleteRemotePaths`, `SaveTextFile`, `WriteIgnoreFile(server, access?, dir, content, expected?, force)` (el `.arkaignore` de una carpeta, §6.3.2: `Saved{stamp}` o `Conflict{current}`), `EnqueueUpload`, `EnqueueDownload`, `CancelTransfer`, `RetryTransfer`, `ClearTransfers` |
| Explorador de datos (§14.13) | `OpenDataExplorer(version, tables?, sampleRows?, createIndexes)` → id (valida la versión y el espacio libre, y encola la conversión), `CloseDataExplorer(explorer)` (cancela, detiene sus sentencias y borra la base temporal), `StopExplorerQuery(explorer, queryId)` ("Detener") |
| Storage | `AddDestination`, `UpdateDestination`, `RemoveDestination`, `TestDestination` (con `measure`: la medida rápida, §6.11.1), `UnlockDestination`, `LockDestination`, `OpenRecoverySource` (§16.2), `ConnectOAuthDestination`, `MoveDestinationRoot` (cambiar la carpeta de un destino, §6.11.2), `TransferDestination(from, to, mode, scope, retargetPlans, removeSource)` → id, `ResumeDestinationTransfer`, `CancelDestinationTransfer` (§6.11.2), `SetDestinationQuota(destination, quota?)` (§6.11.3), `EnableDestinationEncryption`, `ChangeDestinationPassword`, `RotateDestinationKey`, `DisableDestinationEncryption`, `EjectDestination`, `DeliverPendingCopies(destination?)`, `EjectVolume(volume? \| plan?)` («Ya puedes expulsarlo»), `ObserveDestination` (interno: el `VolumeWatcher` y las comprobaciones de los remotos, sin IPC), `PruneDestination(destination, repack?)` ("Compactar ahora", §10.16; implementado como `CompactRepository(destination)`), `CancelPrune(destination)`, `CheckDedupRepository(destination, readData)` (comprobación completa a mano, §10.8; implementada solo la muestra rotatoria, como el comando interno `CheckRepositories(destination?)`), `RepairDedupRepository(destination)` (vuelve a subir los fragmentos perdidos desde otro destino; implementado como `RepairRepository(destination)`), `SetDestinationBandwidth(destination, policy?)` (§10.17), `StartFreshDedupKey` (una época nueva de la clave de deduplicación cuando no se puede recuperar la anterior, §16.1). `ChangePlanTargets` está en *Tasks* |
| Preferencias de interfaz (§14.3) | `SetUiPreferences(key, value?)` (un objeto JSON por clave; `None` lo olvida; sin transacción ni eventos: no es estado de dominio) |
| Settings | `UpdateSettings` (también los límites por servidor, los días de los logs, las notificaciones y la programación de la verificación, y los de segundo plano: `dockIcon` y `openWindowAtLogin`, §14.15), `SetWebhook(url?)` (la URL al llavero), `TestWebhook(url?)`; los umbrales de espacio por defecto (`Settings.space`, §10.9); `SetGlobalBandwidth(policy?)` y `SetServerBandwidth(server, policy?, applyToDatabases)` (§10.17) |
| Segundo plano (§14.15) | `PauseSchedule(until?)` y `ResumeSchedule` (contexto `application::background`; la pausa se guarda en `settings.schedule_pause` y queda en la actividad: `schedule.paused`, `schedule.resumed`) |
| Avisos (§10.9, §10.10) | `SetSpaceWatch(subject, enabled, policy?)` (vigilar o no el espacio de un servidor o un destino, con su umbral propio o el general), `CheckSpaceNow(subject)` (mide ahora: "Comprobar ahora", el monitor y tras probar un acceso), `ObserveSpace(subject, measures)` (interno: una observación medida por otro componente, sin IPC), `MarkAlertsRead(ids \| all)`, `ResolveAlert(id)` (resolver a mano), `ClearResolvedAlerts(olderThanDays?)` ("Limpiar resueltas"; el motor purga a diario las de más de 90 días), `ApplyAlertSignals(signals)` (interno: solo lo despacha el `AlertEngine`, sin IPC) |
| Configuración | `ImportConfig(xml, password?, decisions, defaultAction)` (§9.5) |
| SourceControl | `DetectGitRepositories(server)`, `AddGitRepository(server, path, access?)`, `RemoveGitRepository(repo)`, `ProbeExecCapability(server, access)` (también tras `TestAccess`), `RunGitOperation(repo, operation, confirmation?, safety_backup)` (§6.14) |
| Containers | `CreateContainerGroup`, `RenameContainerGroup`, `ChangeContainerGroupAppearance`, `ReorderContainerGroups`, `SetContainerGroupSelectors`, `MoveContainerToGroup(container_ref, group?)` (sin grupo = `None`), `DeleteContainerGroup`, `SetContainerMonitoring(server, mode)`, `PauseContainerMonitoring` / `ResumeContainerMonitoring` (interruptor global: un ajuste en `container_settings`, no un evento de dominio; IPC `set_container_monitoring_paused`), `ObserveContainers(server, snapshot)` y `MarkDockerUnreachable(server, reason)` (internos: solo los despacha el monitor, sin IPC). Fase 3: `RunContainerAction(server, container, action, confirmation)` → `{ outcome: done | alreadyInState }`, `OpenContainerLogs(server, container, tail, follow, timestamps, sink)` / `CloseContainerLogs(logs_id)` y `SetContainerDbCredentials(server, container_name, user, password)` |
| Pruebas de restauración (§10.11) | `StartDrill(version)` → id (en cola; la de la versión que ya esté en marcha conserva su id), `CancelDrill(drill)`, `UpdateDrillSettings(enabled, every_days, test_server?)`, `SetPlanDrill(plan, cadence, test_server)` (heredar, nunca o cada N días; heredar, ninguno o un servidor que no es el de la tarea) |

### 9.3 Consultas (read models)

| Consulta | Read model | Uso |
|---|---|---|
| `GetSchematic` | `rm_schematic_*` | **Pantalla principal**: nodos (Mac, servidores, recursos), aristas y estado |
| `GetLocalNode` | `rm_local_node` + sistema | Nodo del Mac: nombre del equipo, volumen, espacio y versiones totales |
| `GetPlanDetail` | `rm_plan_detail` | Panel lateral del recurso: datos, próximas ejecuciones y versiones |
| `ListVersions(filter, page)` | `rm_versions` | Registro de copias |
| `ListActivity(filter, cursor, limit)` | `rm_activity` | Registro de actividad, paginado por `(ts, id)` (sin `OFFSET` ni `COUNT(*)`) |
| `GetRunDetail` | `runs` + `run_phases` + log | Detalle de una ejecución (Gantt de fases) |
| `ListPlans` · `ListServers` | `rm_plan_list` · `rm_servers` | Pantallas Tareas y Servidores (ambas aceptan el filtro `group`) |
| `ListDatabases` | agregados `Server` y `BackupPlan` + `rm_resources` | Pestaña Bases de datos (§14.4): los accesos de BD de cada servidor (MySQL/MariaDB, PostgreSQL, MongoDB y Redis) y las bases de datos que copia cada tarea (también en contenedores y los ficheros SQLite, con su ruta), con sus tareas y el tamaño que midió su última copia. El tamaño en vivo lo da `BrowseSource` |
| `ListServerGroups` | `rm_server_groups` | Grupos con su orden, color, nº de servidores y tareas, estado agregado y espacio usado en el Mac. `GetSchematic` los incluye |
| `GetVersionReport(version)` | índice de la versión (§12.3) | Informe de una versión: resumen, equipo, servidor, tarea, fases, tablas, objetos, avisos, log y estadísticas del árbol (ficheros por tipo, los más grandes). Sin índice, solo el resumen |
| `ListVersionFiles(version, dir)` | índice de la versión | Una carpeta del árbol con fechas, permisos, propietario, huella y estado de cada entrada |
| `SearchFiles(query\|glob, plan?, server?, from?, to?, limit)` | índices de al lado | En qué versiones aparece un fichero y con qué huella (más reciente primero, versión a versión y con límite: 200 por defecto, 2 000 como mucho) y la línea temporal de cada ruta. No abre zips |
| `CompareVersions(a, b, change?, page)` | índices de las dos versiones | Ficheros añadidos, borrados y modificados (por SHA-256), paginados, y tablas con filas o `dump_sha256` distintos. `a` es siempre la más antigua |
| `ExportVersionReport(version)` | índice de la versión | El informe como una página HTML autocontenida (estilos de la app, claro y oscuro, sin scripts) |
| `PreviewDataExplorer(version)` | registro + índice de la versión | Diálogo previo del explorador de datos: cabecera, tablas con filas, tamaño en el volcado y tamaño estimado en SQLite, vistas, rutinas y triggers, espacio libre y un explorador ya abierto de esa versión |
| `GetDataExplorer(explorer)` | sesiones en memoria + `SqlSandbox` | Estado y progreso de la conversión y, ya lista, las tablas (filas, tamaño, columnas con tipo original y traducido, claves, índices, `CREATE` original y avisos) y los objetos no convertidos con su SQL |
| `BrowseExplorerTable(explorer, table, sort, filters, offset, limit)` | `SqlSandbox` | Una página de la hoja (≤ 2 000 filas) con su `rowid` y el total que cumple los filtros |
| `GetExplorerCell(explorer, table, rowid, column)` | `SqlSandbox` | Una celda entera para el inspector (≤ 16 MB; los BLOB en base64 con su tipo de imagen) |
| `RunExplorerQuery(explorer, queryId, sql, maxRows?)` · `ExportExplorerResult(explorer, queryId, sql, format)` | `SqlSandbox` | La pestaña SQL: una sentencia de solo lectura (`ok`, `readOnly`, `error`, `timeout` o `stopped`) y su exportación completa a CSV o JSON |

**Detalle de lo implementado (gráficas)**: `GetPlanStats { planId, range: days30 | days90 | year }` devuelve las ejecuciones terminadas de la tarea en la ventana (más antigua primero: resultado, origen, duración, tiempo por fase de todos los intentos, tamaño original y comprimido de su versión, velocidad = bytes originales / tiempo de extracción + compresión, avisos) y un resumen (copias, correctas, fallidas, canceladas, % de éxito sin contar las canceladas, duración y velocidad medias, ahorro de compresión de la última versión y tiempo medio por fase). `GetStorageGrowth { destinationId?, range }` (sin destino: *Este Mac*) devuelve, por día UTC, lo que Arka guardaba al final del día (hoy: ahora), lo que ocupa cada tarea ahora (el *sunburst*), el libre y el total de la última medida de `rm_space`, y la proyección del servicio de dominio puro `GrowthForecast`: pendiente por mínimos cuadrados de la serie diaria desde la primera copia (con 7 días de historia como mínimo); si crece, `daysUntilFull = libre / bytes por día` (nada si pasa de 5 años). Es el mismo dato que §10.9 vigila con umbrales: aquí se anticipa la tendencia («al ritmo actual, el disco se llena en ~4 meses»). La forma de los datos es pura (`application::stats::series`) y usa el reloj de la consulta. Las claves invalidadas son `['planStats', planId]` (fin de una ejecución) y `['storageGrowth']` (versiones y copias guardadas o borradas).

El filtro de grupo (`groupId`) de `ListPlans`, `ListServers`, `ListVersions` y `ListActivity` acepta el id de un grupo o el valor `"ungrouped"` (servidores sin grupo). `RunServerGroupNow` devuelve un informe `{ queued, alreadyRunning, offline }` para el aviso de la UI.
| `GetPlanStats(plan, range)` | `rm_plan_stats` | Gráficas de tamaño, duración y éxito |
| `GetStorageGrowth(destination?, range)` | `rm_storage_history` + `rm_space` | Crecimiento de lo que Arka guarda en un destino (por día), proyección de cuándo se llena y *sunburst* de espacio por servidor y tarea |
| `PreviewRetention(policy, plan?)` | cálculo puro | Previsualización en el asistente |
| `GetDedupRepository(destination)` | `dedup_repositories` + caché del índice | Panel del destino: físico, lógico, ahorro, basura pendiente de compactar, paquetes, épocas de la clave, última compactación y comprobación, y lo atribuido y exclusivo de cada tarea (§7.5) |
| `PreviewPrune(destination)` | caché del índice + `PrunePlanner` | Qué borraría y rehará la compactación, cuánto liberaría y cuánto tráfico costaría; si hace falta desbloquear |
| `GetBandwidth` | ajustes + destinos + servidores | Ajustes → *Red*: los límites y franjas de cada ámbito y los que rigen ahora (§10.17) |
| `PreviewSchedule(schedule)` | cálculo puro | Próximas 5 ejecuciones |
| `GetTrayStatus` | `rm_resources` + `rm_alerts` + restauraciones activas + pausa + volumen | Panel rápido y icono de la barra de menús (§14.15): tareas por estado, copias y restauraciones en curso, recuento y 3 alertas abiertas más recientes, 3 próximas copias, pausa y espacio libre. Solo lee (regla de arquitectura `background_query_handlers_never_write`) |
| `GetUiPreferences(key)` | `ui_prefs` | La disposición personal del esquema de un modo (§14.3); `None` si nunca se guardó |
| `GetVerificationStatus` | ajustes + servicio de verificación | Ajustes → Verificación: programación, última y próxima pasada y progreso de la que esté en curso |
| `GetSpaceOverview(subject?)` | `rm_space` | Espacio de cada servidor y destino: rutas medidas, total, libre, nivel, si la próxima copia cabe, fecha de la medida, o "no disponible" con el motivo |
| `ListAlerts(filter, page)` | `rm_alerts` | Centro de notificaciones: abiertas y resueltas, por tipo, gravedad, servidor, destino y tarea; con su recuento de repeticiones |
| `GetAlertSummary` | `rm_alerts` | Insignia de la campana: no leídas y abiertas por gravedad |
| `PreviewDestinationQuota(destination, quota)` | `version_copies` + `DestinationQuotaEvaluator` | Editor del espacio máximo (§6.11.3): lo ocupado ahora, qué copias se liberarían o qué tareas dejarían de poder guardar, y cuántas versiones de cada tarea caben |
| `PreviewDestinationTransfer(from, to, mode, scope)` · `GetDestinationTransfer(id)` | registro + `rm_destinations` + espacio y velocidad medidos | Asistente "Transferir a otro destino" (§6.11.2): versiones y bytes a copiar, ya presentes, que no caben (FAT32), espacio libre, tiempo estimado y cambios en cada tarea; y el progreso de una migración |
| `ListDestinationTransfers(openOnly)` | `destination_transfers` | Las transferencias recientes (o solo las abiertas: en cola, en marcha o en pausa) para el dock y el panel de un destino (§6.11.2) |
| `PreviewRebuildCatalog` | escaneo del repositorio + `versions` | Vista previa de `RebuildCatalog` (§10.8): qué se añadiría, qué se marcaría como desaparecido o recuperado, qué no tiene tarea y qué no se puede leer |
| `ExportConfig(selection, secrets)` | agregados + llavero | El XML de la configuración (§9.5) y un nombre de fichero; la app abre el diálogo de guardado. Es una consulta: no cambia nada |
| `PreviewImport(xml, password?)` | XML + agregados | Plan de importación (§9.5): nuevos, existentes e inválidos |
| `BrowseSource(server, access, path)` | en vivo (conector) | Explorador de BD, tablas y carpetas en el asistente |
| `PreviewFileSelection(server, access, root, globs)` | en vivo (conector) | Ficheros y bytes que seleccionan los *globs* frente al total, y los `.arkaignore` encontrados con la regla que excluye cada carpeta o fichero de los primeros niveles (§6.3.2) |
| `GetPlan` | agregado `BackupPlan` | Definición guardada de una tarea (formulario de edición) |
| `ListRunOutcomes(from, servers?, plans?)` | `runs` + avisos de `versions` | Resultado, inicio, duración y error de cada ejecución terminada (heatmap del registro y ejecuciones recientes del detalle de una tarea, §14.4) |
| `ListGitRepositories(server?)` | `git_repositories` + `git_capabilities` | Sección Repositorios del panel del servidor, ⌘K y lugares del explorador de ficheros |
| `GetGitStatus(repo)` · `GetGitGraph(repo, skip?, limit?)` · `GetGitCommit(repo, commit)` | en vivo (git en el servidor o espejo de `.git`) | Vista Git: cabecera, grafo (páginas de 200, 1 000 como mucho) y detalle de un commit |
| `PreviewGitOperation(repo, operation)` | en vivo | Impacto, si es destructiva, palabra de confirmación y copia previa que se haría |
| `GetContainerMap` | `rm_container_map` | **Pestaña Contenedores**: servidores (con su modo de monitorización), proyectos compose y contenedores con su último estado conocido |
| `PreviewGroupMembership(selectors, group?)` | `rm_container_map` + `GroupMembershipResolver` | Editor de reglas: qué contenedores entrarían en el grupo y cuáles se quitarían a otro |
| `GetContainerDetail(server, container)` | `rm_container_map` + en vivo (conector) | Panel lateral: puertos, montajes, redes, etiquetas e historial de estado. Solo consulta el conector si la monitorización no está en `Off`. Fase 3: `backupPlans` (tareas de BD de ese contenedor), `dbEngine` (por la imagen) y `actionsAvailable` |
| `GetContainerMetricsHistory(server, container_name, range)` | `container_metrics` | Gráficas 24 h (minutos), 7 d y 30 d (horas) del panel lateral |
| `ListContainerDatabases(server, container_name, engine, user, password)` | en vivo (`docker exec`) | Asistente "Crear tarea de copia": prueba el login y lista las BD; no guarda nada |
| `ListDockerVolumes(server)` | en vivo (lista de solo lectura de Docker) | Asistente de tareas, origen «Volumen Docker» (RF-58): volúmenes, su carpeta en el servidor y los contenedores que los montan con su estado |
| `ListDestinations` | `rm_destinations` | Pantalla Destinos y cuarta columna del esquema: tipo, estado, espacio, cifrado, versiones y copias pendientes; con repositorio deduplicado, físico, lógico y basura. `GetSchematic` los incluye |
| `GetDestinationDetail(destination)` | `rm_destinations` + `version_copies` | Panel lateral del destino: espacio por tarea, copias pendientes y cifrado |
| `DetectVolumes` | en vivo (`VolumeWatcher`) | Asistente: volúmenes montados con su tipo detectado, sistema de ficheros y espacio |
| `BrowseDestination(destination, path)` | en vivo (destino) | Asistente: elegir la carpeta raíz en un volumen, servidor o bucket |
| `LocateVolume(path)` | en vivo (`VolumeWatcher`) | Asistente de tareas: si una carpeta está en un volumen extraíble (su UUID y la ruta relativa, §6.3.1) |
| `PrepareDestinationEncryption` | cálculo puro (`Encryptor`) | Asistente de cifrado: la clave de recuperación de la hoja (§16.1) |
| `GetDestinationAdvice(planId?, sizeBytes?)` | `rm_destination_stats` + `rm_destinations` | Paso *Destinos* de los asistentes: tiempo por copia, recomendados y avisos (§6.11.1) |
| `GetDrillStatus` | en memoria (`DrillProgress`) | Las pruebas de restauración en cola y en marcha, con su fase y su progreso (§10.11) |
| `ListDrills(plan?, version?, page)` | `rm_drills` | Historial de pruebas de restauración de una tarea o una versión; `ListVersions` añade a cada versión su última prueba (`drill`) |
| `GetDrillSettings` | `settings` + `drill_plan_settings` + `drills` | Ajustes → Prueba de restauración: la programación, el servidor de pruebas, las horas de poca actividad y cada tarea con su última y su próxima prueba |
| `DetectRecoverySources` · `GetRecoverySnapshot(destination)` | volúmenes en vivo + `.arka/` del destino | "Recuperar desde mis copias" (§16.2) |

### 9.4 Proyecciones

```mermaid
flowchart LR
    H[Command handler] -->|tx| WM[(Tablas de escritura)]
    H -->|misma tx| OB[(outbox)]
    OB --> RELAY[OutboxRelay] --> BUS{{EventBus<br/>tokio::broadcast}}
    BUS --> P1[SchematicProjector] --> RM1[(rm_schematic_*)]
    BUS --> P2[CatalogProjector] --> RM2[(rm_versions)]
    BUS --> P3[ActivityProjector] --> RM3[(rm_activity)]
    BUS --> P4[ContainerMapProjector] --> RM4[(rm_container_map)]
    BUS --> P5[DestinationsProjector] --> RM5[(rm_destinations)]
    BUS --> UIB[UiBridge] --> TAURI[[emit a la UI]]
```

- Los proyectores son idempotentes (`projection_offsets`) y se pueden reconstruir.
- Tras cada proyección, el `UiBridge` emite `readmodel://invalidated { keys }` y la UI invalida esas *query keys*. La UI no calcula estado de dominio.
- **Agrupación de invalidaciones**: las claves de una ráfaga (retención, sincronizador, `RebuildCatalog`, importación…) se acumulan durante 150 ms y se emite **un solo** `readmodel://invalidated` con la unión, sin duplicados y sin claves que ya cubre un prefijo más corto (`['plan']` invalida `['plan', id]`; `plan` y `plans` nunca se confunden). `run://state`, `restore://state`, `server://health`, el planificador y el aviso al monitor del repositorio siguen siendo inmediatos. Si el *bridge* se retrasa (`Lagged`), invalida de una vez todas las claves raíz más las que tenía pendientes.
- La UI invalida con `refetchType: 'active'` y `cancelRefetch: false`: solo se refetchean las consultas montadas y una petición en vuelo no se cancela; como su respuesta puede ser anterior al cambio, esa consulta se vuelve a invalidar en cuanto termina.
- `rm_resources` se refresca con `TargetsChanged` (destinos y papeles) y, para todas las tareas del servidor, con `ServerUpdated`, `AccessAdded` y `AccessRemoved` (el candado de tránsito depende de sus accesos).
- **Compactación del outbox**: al terminar cada `catch_up`, y solo hasta el menor `projection_offsets.last_event_id` (todos los proyectores lo aplicaron) y con `dispatched_at` no nulo, se borra la telemetría que ya no hace falta reconstruir: `SpaceObserved`, una por sujeto (`subject_kind`, `subject_id`); `ContainerInventoryObserved`, una por servidor; y `DestinationSpeedMeasured`, las 40 más nuevas por destino (las mismas que conserva `DestinationStatsProjector`). No se borra nada más, para que reconstruir siga dando el mismo estado. Un índice `outbox (event_type, id)` hace barata la compactación y la búsqueda del `RetentionChanged` inicial de la actividad.
- `rm_resources` guarda también el tránsito, los destinos y el volumen de origen de cada recurso (`transit_json`, `targets_json`, `source_volume_json`), así `GetSchematic` no carga los agregados de servidores ni de tareas ni hace `statvfs` (usa `rm_space`). La tarjeta de `GetDedupRepository` tiene su propia clave (`['dedupRepository', destino]`) y solo se invalida cuando cambia el repositorio.

---

### 9.5 Exportar e importar la configuración (XML)

Sirve para hacer copia de la configuración, migrar Arka a otro equipo o compartir la definición de unos servidores. **Nunca contiene copias de datos**: solo la configuración.

**API**: la consulta `ExportConfig(selection, secrets)` → el XML (la app lo guarda con el diálogo del sistema y lo anota en la actividad, `config.exported`); la consulta `PreviewImport(xml, password?)` → plan de importación (con una contraseña incorrecta, `wrong_password`); el comando `ImportConfig(xml, password?, decisions, defaultAction)` → resultado. Todo en el contexto `application::ops` (puertos `ConfigCodec`, `ConfigCipher`), con el XML en `infrastructure::config_xml` (`quick-xml` para leer y un escritor propio).

- **Selección**: todo, o una selección de grupos, servidores y tareas. Al marcar una tarea se incluye su servidor y sus destinos, y al marcar un servidor, su grupo (`destinationIds` añade destinos que no usa ninguna tarea elegida). Opcionalmente, los ajustes de la app.
- **Secretos** (contraseñas, frases de paso de claves):
  - `Exclude` (por defecto): el XML no lleva ningún secreto y, al importar, esos accesos quedan marcados como "falta la contraseña".
  - `EncryptWith(password)` (la misma política que la contraseña de un destino, §16.1: 12 caracteres y fortaleza 3 como mínimo, `check_password`; la UI muestra el mismo medidor): se genera una identidad `age` X25519 aleatoria, se cifra **una vez** con la contraseña ([`age`](https://age-encryption.org) en modo contraseña, scrypt: la parte lenta, ~1 s) y va en `<encryption scheme="age-scrypt-x25519" key="…"/>`; cada secreto va cifrado con `age` para esa identidad y en base64. Una contraseña incorrecta falla al abrir la identidad (`wrong_password`), antes de tocar nada. Con la CLI `age` y la contraseña se descifra igual.
  - Secretos: `password`, `passphrase`, `tunnel-password`, `tunnel-passphrase` (dentro de `<tunnel>`), la URL del webhook (`url`) y, en los destinos, los de su acceso SFTP/FTP, la clave secreta de S3 (`secret-key`) y la contraseña de WebDAV (`password`). Uno que no viaja aparece como `<secret ref="…"/>` vacío.
  - Los ficheros de clave privada **nunca** se incluyen: solo su ruta.
- **Imágenes** de la apariencia: incrustadas en base64 (son PNG de 256 × 256, unos 20–60 KB) dentro de `<images>`, referenciadas por su SHA-256.
- **Destinos** (§6.11) en `<destinations>`: tipo, nombre, si está activado, su ubicación (`<volume uuid root share>`, `<remote host root>` con el `<access>` escrito como el de un servidor, `<s3>` o `<webdav>`), los datos **públicos** de su cifrado (`<encryption recipient key>` y sus `<previous>`: la identidad vive, sellada con la contraseña, en el propio destino, §16.1) y su espacio máximo (`<quota max-bytes when-full warn-at-percent>`). Su estado de conexión es de cada equipo y no viaja. *Este Mac* viaja con su nombre y su cuota, pero su carpeta es de cada equipo.
- **Tareas**: además, sus destinos (`<targets>`: un `<target destination role>` por destino, con su `<retention>` propia si la tiene; sin `<targets>` = solo *Este Mac*), sus scripts (`<hooks>` con `<before>`/`<after program timeout-s on-failure>` y sus `<arg>`, §10.12), sus condiciones (`<conditions ac-power-only avoid-metered>` con sus `<ssid>`, §10.13), el volumen extraíble de su origen y «Al conectarlo» (§6.3.1). Los ajustes llevan las condiciones generales y el despertar (`<conditions … wake-for-copies>`).
- **Compatibilidad**: el formato 1 crece solo con elementos y atributos **opcionales** (el XSD los describe), así que todo fichero anterior sigue siendo válido e importándose; un Arka anterior los ignora (lee «Al conectarlo» como manual y la tarea solo con *Este Mac*).

**Formato** (versionado, con su esquema publicado en [`docs/schema/arka-config-1.xsd`](schema/arka-config-1.xsd) y un fichero de la versión 1 guardado como *fixture* en `app/tests/fixtures/arka-config-1.xml`, que toda versión futura debe seguir importando):

```xml
<?xml version="1.0" encoding="UTF-8"?>
<arka-config xmlns="https://github.com/josAlba/Arka/config/1" version="1"
             exported-at="2026-11-26T21:00:00Z" app-version="0.1.0">
  <encryption scheme="age-scrypt-x25519" key="YWdlLWVuY3J5cHRpb24…"/>
  <groups>
    <group id="01936f…" name="Producción" position="0">
      <appearance color="identity-4" icon="lib:building"/>
    </group>
  </groups>
  <servers>
    <server id="01936f…" name="web-01" host="10.0.0.12" group="01936f…">
      <appearance color="hue:212" icon="img:9f2c…e41a"/>
      <tags><tag>tienda</tag></tags>
      <access kind="mysql" port="3306" user="backup" tls="preferred">
        <secret ref="password" encrypted="age">YWdlLWVuY3J5cHRpb24…</secret>
        <tunnel host="bastion.example.com" port="22" user="jump" auth="password" host-key="SHA256:Kx9…">
          <secret ref="tunnel-password" encrypted="age">YWdlLWVu…</secret>
        </tunnel>
      </access>
      <access kind="sftp" port="22" user="deploy" auth="privateKey" key-path="~/.ssh/id_ed25519"
              host-key="SHA256:Kx9…">
        <secret ref="passphrase"/>                     <!-- no exportada -->
      </access>
      <access kind="docker" transport="sftp" socket="/var/run/docker.sock" monitoring="on_demand"/>
    </server>
  </servers>
  <destinations>
    <destination id="00000000-0000-7000-8000-000000000001" name="Este Mac" kind="thisMac" enabled="true"/>
    <destination id="01936f…d1" name="NAS oficina" kind="sftp" enabled="true">
      <remote host="nas.example.com" root="/backups/arka">
        <access kind="sftp" port="22" user="arka" auth="password" host-key="SHA256:Kx9…">
          <secret ref="password" encrypted="age">YWdlLWVu…</secret>
        </access>
      </remote>
    </destination>
    <destination id="01936f…d2" name="Pendrive azul" kind="usbStick" enabled="true">
      <volume uuid="1234-ABCD" root="Arka"/>
      <encryption recipient="age1…" key="ab12cd34ef56ab78"/>
      <quota max-bytes="500000000000" when-full="freeOldest" warn-at-percent="90"/>
    </destination>
  </destinations>
  <tasks>
    <task id="01936f…" server="01936f…" name="shop (MySQL)" enabled="true" misfire="runOnce"
          folder="web-01/db-shop">
      <source kind="database" access="mysql" database="shop">
        <tables mode="all"/><exclude-data><table>logs</table></exclude-data>
      </source>
      <schedule kind="cron" expression="15 3 * * *"/>
      <retention keep-last="7" min-keep="1"><gfs daily="7" weekly="4" monthly="6" yearly="1"/></retention>
      <options compression="deflate" level="6" retries="3" connect-timeout-s="10" run-timeout-s="7200"/>
      <targets>
        <target destination="01936f…d1" role="primary"/>
        <target destination="01936f…d2" role="copy"><retention keep-last="4" min-keep="1"/></target>
      </targets>
      <hooks>
        <before program="/usr/local/bin/maintenance" timeout-s="60" on-failure="abortRun"><arg>on</arg></before>
        <after program="/usr/local/bin/maintenance" on-failure="warnAndContinue"><arg>off</arg><arg>{outcome}</arg></after>
      </hooks>
      <conditions ac-power-only="true" avoid-metered="true"><ssid>Oficina</ssid></conditions>
    </task>
  </tasks>
  <settings max-concurrent-runs="4" max-runs-per-server="1" default-min-keep="1" run-log-retention-days="90">
    <server-limit server="01936f…" limit="2"/>
    <notifications run-failed="true" restore-failed="true" low-space="true" host-key-changed="true"
                   verification-failed="true" run-succeeded="false">
      <webhook><secret ref="url" encrypted="age">YWdlLWVu…</secret></webhook>
    </notifications>
    <verification enabled="true" every-days="7" window-start-hour="1" window-end-hour="6"/>
  </settings>
  <images><image sha256="9f2c…e41a" mime="image/png">iVBORw0KGgo…</image></images>
</arka-config>
```

**Importación**:

1. Se **analiza el XML de forma segura**: sin DTD ni entidades externas (protección contra XXE), con un tamaño máximo de 20 MB y la versión comprobada. Una versión mayor que la soportada se rechaza con un mensaje claro.
2. Cada elemento se valida con los **constructores del dominio** (los mismos que al crear desde la UI), así que un XML editado a mano nunca crea datos inválidos.
3. `PreviewImport` devuelve un **plan**: qué es nuevo, qué ya existe (por nombre o por id) y qué es inválido (con el motivo). Un destino ya existe si tiene el mismo id, el **mismo sitio** (el mismo volumen y carpeta, el mismo servidor, protocolo, puerto y ruta, el mismo bucket y prefijo, o la misma colección WebDAV) o el mismo nombre. Una tarea es inválida si uno de sus destinos no está en el fichero o no es válido, si sus destinos no tienen exactamente un principal, si uno es el volumen de su origen, o si tiene scripts y su servidor no tiene SSH (SFTP) ni acceso local. *Este Mac* no es un elemento: el del fichero es siempre el de este equipo.
4. El usuario decide por cada conflicto: **Saltar**, **Reemplazar** o **Importar como copia** (renombrando "web-01 (2)"). Hay atajos para aplicar la misma decisión a todos.
5. `ImportConfig` lo aplica **en una sola transacción**: o entra todo o no entra nada. La parte lenta (abrir la identidad con scrypt y normalizar las imágenes) va antes; después, en la transacción, los grupos, servidores, tareas y ajustes, y los secretos al llavero al final (si uno no se puede escribir, se deshace la transacción y se borran los ya escritos). Los ids nuevos se regeneran y las referencias internas (grupo, servidor, imagen) se reasignan. Las tareas nuevas o importadas como copia entran **en pausa**, para que no empiecen a copiar antes de revisar los accesos y las contraseñas; conservan su carpeta del repositorio (`folder`) si está libre, para que un Arka recuperado encuentre sus versiones. **Reemplazar** mantiene el id y el estado del elemento existente (un servidor actualiza sus datos y sus accesos, sin quitar los que no vienen; una tarea, su nombre, recurso, programación, retención y opciones). Las tareas de un servidor nuevo o copiado son siempre nuevas; las de un servidor que se salta van al existente si este puede ejecutarlas, y si no, se saltan. Los elementos inválidos siempre se saltan. Los ajustes siempre "existen": se reemplazan o se saltan.
   - **Destinos**: se aplican antes que las tareas, que apuntan a los destinos con el id que toman aquí (*Este Mac* al de este equipo). Uno nuevo (o como copia, "Pendrive azul (2)") se da de alta con sus secretos al llavero bajo su id nuevo (`arka/<destino>/…`, como el asistente), los datos públicos de su cifrado, su cuota y si está activado; las claves privadas siguen en el propio destino, así que un destino cifrado se abre con su contraseña igual que antes. **Saltar** usa el existente; **Reemplazar** le aplica el nombre (si está libre), el tipo, la ubicación, la cuota y si está activado, conserva sus secretos si no vienen en el fichero y **nunca cambia su cifrado** si ya cifraba (solo lo activa si no lo hacía). Un destino del **mismo sitio** nunca se importa como copia (serían dos destinos escribiendo en la misma carpeta): "Importar como copia" lo trata como Saltar. Así "Recuperar desde mis copias", que importa como copia, reutiliza el destino que acaba de abrir. Su estado de conexión lo pone el equipo (el monitor de destinos o el siguiente arranque).
   - **Tareas**: con sus destinos, sus scripts y sus condiciones; **Reemplazar** también los sustituye. Si al aplicarlas un destino no se importó o ya no encaja (el volumen de su origen), la tarea se salta.
   - **Qué ajustes viajan**: concurrencia (global, por servidor y los límites de cada servidor, reasignados), `min_keep` por defecto, días de los logs, notificaciones y webhook (como secreto), la verificación, las condiciones generales y el despertar (§10.13), y el nombre y la cuota de *Este Mac*. Las rutas del equipo (repositorio y staging) no viajan.
   - Los accesos sin su contraseña se listan en el resultado (`missingSecrets`), y los destinos sin su contraseña o clave en `missingDestinationSecrets`.
6. Las huellas SSH importadas se conservan, pero el primer acceso real las vuelve a comprobar (TOFU).
7. Todo queda en el registro de actividad (categoría `config`): los eventos de cada elemento creado o cambiado y un resumen (`config.imported`).

**Seguridad del análisis** (`XmlConfigCodec`): el tamaño se comprueba antes de leer; un `<!DOCTYPE>` se rechaza (y con él las entidades externas y las definidas: XXE y *billion laughs*); solo se aceptan las cinco entidades predefinidas y las referencias de carácter; anidamiento máximo de 32; raíz `arka-config` con el espacio de nombres de la versión 1; `version` mayor que la soportada → `config_unsupported_version`. Errores: `config_too_large`, `config_malformed`, `config_unsupported_version`, `password_required`, `wrong_password`.

**En la UI**: Ajustes → *Configuración* → "Exportar…" (árbol de selección, opción de secretos y diálogo de guardado del sistema) e "Importar…" (selector de archivo → vista previa con la lista de nuevos, conflictos e inválidos → decisiones → resultado). También están en ⌘K y en el menú de un grupo o servidor ("Exportar este grupo…").

## 10. Motor de ejecución y planificación

### 10.1 Componentes

```mermaid
flowchart LR
    SCH[Scheduler<br/>tick 1 s · Clock] -- "fire(plan_id)" --> CB[CommandBus · RunPlanNow]
    CB --> Q[RunQueue]
    Q --> EX[RunExecutor · JoinSet]
    EX -- "Semaphore global (4)" --> W1[Run #1]
    EX -- "Semaphore por servidor (1)" --> W2[Run #2]
    EX --> W3[Run #n]
    W1 & W2 & W3 --> PIPE[Pipeline]
    PIPE --> BLK[[spawn_blocking<br/>zip · sha256 · age]]
    EX -. "≥1 activa" .-> PWR[PowerAssertion<br/>impide el reposo]
```

- **Scheduler**: carga las tareas habilitadas y calcula `next_fire`. Para los **misfires** (la app estaba cerrada o el Mac dormido), se configura por tarea `RunOnce` (por defecto) o `Skip`.
- **Concurrencia**: un semáforo global configurable (4 por defecto) y otro por servidor (1 por defecto, para no saturar el servidor). Si una tarea ya está en curso, la nueva ejecución queda como `Skipped`.
- **Aislamiento**: un *panic* se traduce en `Failed`, se limpia y el resto continúa.
- **Anti-reposo**: mientras haya ejecuciones activas se mantiene una *power assertion* (crate `keepawake`): IOKit en macOS y `SetThreadExecutionState` en Windows. Como en Windows el estado pertenece al hilo que lo fija, la asersión vive en un hilo propio que la crea y la suelta.
- **Salud periódica sin credenciales**: el `HealthMonitor` (60 s) comprueba **alcanzabilidad**: conecta por TCP al extremo del acceso (el servidor, el bastión del túnel o del acceso SFTP, o este Mac) y, en SSH/SFTP, Docker/túneles y FTP/FTPS explícito, lee el saludo del protocolo. No lee el llavero ni autentica: `Online` = responde (y el saludo es el esperado), `Degraded` = responde con una huella sin confirmar o un saludo ajeno, `Offline` = no conecta. «Probar acceso» sigue siendo la prueba completa (credenciales, versión, huella y TLS).
- **En reposo**: sin ejecuciones, el muestreador de progreso y el relay del *outbox* duermen en señales (`Notify`); el monitor de volúmenes lee `getfsstat` sin lanzar `/sbin/mount`; `system_profiler` de un modelo desconocido se resuelve en segundo plano; y una ventana oculta pausa react-query y el progreso en vivo (se reanuda al mostrarla).
- **Segundo plano**: la app vive en la barra de menús (macOS) o en el área de notificación (Windows). Cerrar la ventana no detiene el scheduler y se registra como *login item* (`tauri-plugin-autostart`: LaunchAgent en macOS, clave `Run` de `HKCU` en Windows; ambos arrancan con `--hidden`). El icono, el panel rápido y el menú se describen en §14.15.
- **Recuperación tras un cierre**: al arrancar, las ejecuciones `Queued` se reanudan y el resto se cierra como `Interrupted`, salvo la que murió en `Cataloging` con el zip ya confirmado: si su `manifest.json` la nombra, todas las entradas pasan el CRC y el SHA-256 coincide con su `.sha256`, la versión se **adopta** (se registra y la ejecución termina `Succeeded`); si no es coherente, se borra y se anota en la actividad. Los zips de otras ejecuciones no se tocan.

### 10.2 Pipeline por fases

| Fase | BD | Ficheros | Progreso | Hilo |
|---|---|---|---|---|
| `Preparing` | Resuelve secretos, conecta, comprueba que el destino principal está disponible y el espacio libre en staging y en él, y estima el tamaño (`information_schema`) | Conecta y lista el árbol remoto con los filtros (total de ficheros y bytes); por SFTP, hasta 16 carpetas a la vez en la misma sesión | indeterminado, con el paso en curso y, al recorrer, ficheros, bytes y carpeta (§10.4) | async |
| `Extracting` | Volcado consistente → `staging/<run>/<db>.sql` | **Streaming** de cada fichero → entrada del zip | filas/tablas o bytes/ficheros | async |
| `Compressing` | `.sql` → `staging/<run>/<versión>.zip` + `manifest.json` | (ocurre a la vez que `Extracting`) Se cierra el zip y se escribe el manifiesto | bytes | **blocking** |
| `Verifying` | Reabre el zip en staging, comprueba los CRC de todas las entradas y calcula el SHA-256 | igual | bytes | **blocking** |
| `Storing` | Entrega el zip a cada destino disponible de la tarea, primero el principal y después las copias: cifra con `age` en *streaming* si el destino lo pide, lo escribe de forma atómica (ADR-011 §4), lo comprueba y escribe su `.sha256`. Un destino ausente deja la copia `Pending` | igual | bytes y destinos | async (cifrado en **blocking**) |
| `Cataloging` | Registra `BackupVersion` con el estado de cada copia (`Available` o `Pending`) | igual | — | async |
| `Retention` | `RetentionEvaluator` en cada destino conectado (§7.4) → borra ficheros y marca esas copias `Deleted` en el registro | igual | n/total | async |
| `Cleanup` | Borra `staging/<run>` y los `.partial` o subidas a medias de esta ejecución en los destinos. Se ejecuta **siempre** | igual | — | async |

En la UI, `Extracting` + `Compressing` se muestran como "Descargando" o "Volcando" y "Comprimiendo", y `Storing` como "Guardando en 3 destinos".

Una tarea en modo **incremental deduplicada** (§6.3.3) recorre las mismas fases con otro contenido: lee solo lo cambiado, empaqueta los fragmentos nuevos, sube los paquetes mientras lee y confirma la versión escribiendo su árbol (§10.15). En la UI, "Leyendo cambios", "Empaquetando" y "Guardando".

### 10.3 Cancelación y errores

- La cancelación se comprueba en puntos seguros (entre tablas, cada N MB y entre ficheros) y sigue el camino `Cancelling → Cleanup → Cancelled`, sin dejar `.partial` ni staging.
- Clasificación de `RunError`:
  - `Transient`: red, timeout o *lock* de BD. Se reintenta con backoff `base·2ⁿ` y *jitter*.
  - `Permanent`: credenciales, permisos, recurso inexistente o disco lleno. No se reintenta.
- Los mensajes son accionables y en español: "Sin espacio en *Backup SSD*: faltan ~3,1 GB → Revisar retención".
- **Un fallo en una copia** (no en el principal) no hace fallar la ejecución: la copia queda `Pending` si el error es transitorio o `Failed` si es permanente, la ejecución termina `Succeeded` con aviso y el sincronizador se encarga del resto (§10.6). Tampoco un error de la base de datos de Arka al preparar una copia (leer su destino o su espacio máximo): la copia queda `Pending` con un aviso en el log.
- **Fichero que cambia, desaparece o no se puede leer** (sin permiso, o bloqueado por otro proceso en Windows) **y carpeta que el listado no puede leer** (ficheros): se registra un *warning*, se continúa y la versión se marca "con avisos" (ámbar en el registro). Solo un error que no sea de una ruta concreta (red, protocolo, disco lleno) hace fallar el intento.

### 10.4 Progreso en tiempo real

En las copias ZIP por SFTP se pueden anticipar hasta ocho ficheros pequeños
(≤64 KiB cada uno) por lote, manteniendo un solo escritor ZIP. Una ventana de
un `READ` por fichero pequeño evita sondeos especulativos más allá de EOF;
los grandes mantienen la ventana de transferencia habitual. Un tamaño de listado
no es una marca de EOF. Si un fichero crece por encima del límite de memoria,
se vuelve a abrir en streaming. Si el servidor rechaza la concurrencia adicional,
la copia continúa con el lector normal. El tiempo de espera del lector se mide
solo mientras se esperan datos, sin contar la contrapresión del ZIP, y exige
1 KiB de avance útil cada 60 s: una respuesta a cuentagotas también es un bloqueo.

Al cerrar el ZIP se conoce el coste de verificarlo: tamaño del ZIP para SHA-256
más la suma **de todas** sus entradas descomprimidas para CRC, incluido el índice.
La entrega del ZIP se presupuesta aparte.
Si cambia la estimación, se reparte el porcentaje restante sobre el trabajo
pendiente; el 100 % queda reservado al éxito. Un reintento reinicia los
contadores y muestra su número. En extracción se muestran los ficheros
completados y su velocidad; tras cinco segundos sin muestras se retira la ETA.
Presupuesto de la #79: **30 minutos** desde la orden de copia hasta la
entrega verificada en SSD local para 1 GB decimal en 100.000 ficheros,
SFTP estable, 20 ms de RTT y sin límite de ancho de banda configurado.

- Cada ejecución publica en un `tokio::sync::watch`. El `UiBridge` muestrea todas las ejecuciones activas cada **100 ms** y emite un único `run://progress` con un array.
- En un bucle por destinos, `items_total` es el número de destinos y no decrece; `items_done` avanza de 0 a N (el total anterior se pasaba como "restantes" y la UI veía 3, 2, 1…).
- Cada muestra contiene: `{ run_id, plan_id, server_id, phase, destination_id?, retry_attempt?, percent?, bytes_done, bytes_total?, items_done, items_total?, files_per_second?, throughput_bps, eta_s?, current_item?, limit_bps?, step?, found_bytes?, found_dirs? }`.
- **Preparando** no tiene un final conocido, así que la UI no muestra porcentaje: enseña una barra indeterminada y el **paso** en curso (`step`: `connecting` «Conectando», `listing` «Recorriendo el origen», `estimatingDatabase` «Estimando la base de datos», `checkingDestination` «Comprobando el destino», `runningHook` «Ejecutando el script previo»). Mientras recorre un origen de ficheros, `items_done` son los ficheros encontrados, `found_bytes` sus bytes, `found_dirs` las carpetas leídas y `current_item` la carpeta que se está leyendo: «12 340 ficheros · 1,2 GB · /root/…/img» (ruta acortada por el medio). Los bytes encontrados no son `bytes_done`: no cuentan como velocidad ni como avance.
- **Listado observado**: `FileSource::list_observed` recibe un `ListingObserver` y los motores (SFTP, FTP, local y los volúmenes Docker, que se leen por SFTP o en local) le informan **mientras recorren**, como mucho cada 100 ms y una vez más con los totales. El listado SFTP lee hasta **16 carpetas a la vez** (`LIST_CONCURRENCY`) en la misma sesión: cada `read_dir` es una ida y vuelta, así que un árbol de miles de carpetas por internet se recorre ~13× más rápido (medido: 157 carpetas a 20 ms de RTT, 16,9 s → 1,2 s). Los ficheros de exclusión de una carpeta se siguen leyendo antes que sus entradas, una carpeta se lee solo después de su padre y el resultado se ordena al final (el mismo que uno a uno). FTP sigue leyendo una carpeta detrás de otra (una conexión hace una transferencia a la vez).
- **Listado en el staging**: el pipeline no guarda el árbol en memoria. Mientras recorre el origen vuelca cada entrada (fichero, carpeta o enlace, con sus metadatos) a un fichero temporal de filas, `staging/<run>/listing.rows`, y lo lee después por lotes acotados para preparar la copia (detección de cambios, bytes por leer) y para construir el zip o el árbol incremental. `Cleanup` borra ese fichero con el resto del staging en el éxito, el fallo y la cancelación. Así un origen de millones de ficheros no crece con el árbol (RNF-02).
- El frontend interpola entre muestras (*springs*) para que las líneas y los anillos avancen de forma continua a 60 fps.

### 10.5 Monitor de contenedores

El `ContainerMonitor` (infraestructura) es un componente aparte del motor de copias: tiene **su propia conexión SSH por servidor** y no comparte semáforos con las ejecuciones. Cerrar o desactivar la monitorización nunca afecta a una copia en curso.

**¿Cuándo hay conexión?** Lo decide el modo de cada servidor junto con quién está mirando:

| Modo | Nadie mirando | Alguien mirando (pestaña Contenedores visible o panel del servidor abierto) |
|---|---|---|
| `Off` | Sin conexión | **Sin conexión**: se ve el último inventario, marcado como "Monitorización desactivada", con un botón para activarla |
| `OnDemand` (por defecto) | Sin conexión (se cierra tras **30 s** sin nadie mirando) | Conectado, muestras cada **2 s** |
| `Always` | Conectado, comprobación cada **60 s** (inventario, estado y `stats` para el histórico) | Conectado, muestras cada **2 s** |

- **Pausa global** (Ajustes o menú de la barra superior): cierra todas las conexiones de Docker y se comporta como `Off` en todos los servidores, sin cambiar su configuración. Se ve como un aviso en la pestaña.
- La UI comunica qué está mirando con `set_container_watch(server_ids)` (§15). No es un comando de dominio: solo cambia la cadencia del monitor. Al ocultar la ventana o salir de la pestaña, la lista se vacía.
- El monitor también respeta la salud del servidor: si está `Offline`, no reintenta más de una vez por minuto.
- **Ciclo de una muestra**:
  1. `GET /containers/json?all=true` → inventario. Si ha cambiado algo, se despacha `ObserveContainers` y el agregado decide qué eventos emitir (§6.8).
  2. Solo si alguien está mirando: `GET /containers/{id}/stats?stream=false&one-shot=true` de cada contenedor en marcha, como mucho 8 en paralelo.
  3. Se calculan las tasas con la muestra anterior (CPU % = Δ`cpu_usage.total_usage` / Δ`system_cpu_usage` × `online_cpus` × 100; memoria = `usage − inactive_file`; red y E/S en bytes/s) y se guardan en una ventana circular de 10 minutos por contenedor.
  4. Se emite `containers://metrics` (≤ 1 cada 2 s por servidor), solo si alguien mira.
  5. Las tasas alimentan el **histórico agregado** (fase 3, `SqliteMetricsHistory`): cada muestra se acumula en su minuto; al cerrarse un minuto se guarda su punto (media y máximo de CPU y memoria, límite de memoria y medias de red y E/S) y se **funde en su hora** (media ponderada por muestras y máximos). Tabla `container_metrics` (migración `0011`), por nombre de contenedor; los minutos se borran a las **24 h** y las horas a los **30 días** (purga como mucho una vez por hora). Con `OnDemand` solo hay histórico mientras alguien mira.
- **Acciones** (fase 3, RF-32): `RunContainerAction` comprueba que la monitorización está activa y sin pausa (`container_monitoring_off`) y la confirmación, espera la **plaza del servidor** (`ServerSlots`: nunca a la vez que una copia o una restauración de ese servidor), actúa por su propio puerto (`ContainerActuator`, otra conexión y la lista blanca de acciones; el monitor no puede llegar a él) y lo audita. `OpenContainerLogs` no toma la plaza; los logs van por un canal de Tauri (como la terminal) y nunca se guardan ni se registran. Como mucho 8 flujos de logs a la vez; se cierran al salir de la app.
- **Errores**: un fallo de conexión o de la API con la monitorización activa marca el inventario como `Unreachable` (con el motivo: credenciales, socket sin permisos, Docker parado o reenvío de sockets prohibido). Se reintenta con backoff (2 s → 60 s).
- **Implementación** (`infrastructure::containers::ContainerMonitor`): un supervisor y una tarea por servidor con Docker; un canal `watch` de "generación" despierta a las tareas cuando cambian el modo, la pausa o la lista de mirados. Una **sesión** (`ContainerSession`) por servidor mantiene la conexión SSH y una caché de `inspect`; el panel lateral la reutiliza (`ContainerInspector`) y, si no hay sesión, solo abre una cuando el modo no es `Off` ni hay pausa. El `stats` de cada contenedor va en paralelo (máx. 8 canales) y la ventana de 10 min vive en memoria (`MetricsWindow`); `get_container_metrics(server)` la devuelve al abrir la pestaña. OpenSSH contesta igual ("connect failed") al reenvío prohibido, al socket inexistente y al socket sin permisos: tras el fallo, una sonda (`test -S/-r/-w` del socket) distingue el motivo. Sin reenvío permitido, se usa la CLI por `exec`.


### 10.6 Sincronizador de copias

Entrega las copias `Pending` a sus destinos fuera de las ejecuciones (ADR-011):

- **Cuándo**: al montarse un volumen conocido (`VolumeWatcher`), cuando un destino remoto vuelve a responder, con reintentos con *backoff* (1 min → 1 h) y con el botón "Entregar ahora".
- **De dónde**: lee la versión de la copia del **principal** (si el principal es remoto, la descarga en *streaming*), comprueba su SHA-256 contra el de la versión, la cifra si el destino lo pide y la escribe con la misma escritura atómica que `Storing`. Si la copia leída no coincide, se marca `Corrupt` (`VersionCorruptDetected` y su alerta), la copia pendiente sigue pendiente y se prueba con otro destino que tenga la versión `Available` (descifrándola si está cifrada); así el daño de un destino nunca pasa a los demás. Nunca usa el staging de una ejecución.
- **Concurrencia**: semáforo propio (2 entregas a la vez y 1 por destino), independiente del de las ejecuciones. Mantiene la *power assertion* mientras entrega.
- **Después** de entregar, aplica la retención pendiente de ese destino (§7.4).
- **Restos con el mismo nombre**: el fichero que haya en el destino con el nombre de una copia pendiente (una copia dañada que se repara, §10.8, o una entrega que se cortó antes de registrarse) se borra justo antes de escribir la nueva, con el origen ya comprobado.
- **Progreso**: `destination://progress` (§15), dibujado como partículas en la línea Mac → destino.
- **Errores**: los transitorios (red, volumen desmontado) dejan la copia pendiente; los permanentes (credenciales, FAT32 con versiones de más de 4 GB, cuota llena) la dejan con error, con la línea en rojo y un mensaje accionable. Nada de esto cambia el resultado de la ejecución que creó la versión.
- **Tareas borradas**: el sincronizador solo recorre tareas vivas, así que `DeletePlan` cierra las copias `Pending` de sus versiones como `Failed` con el código `PLAN_DELETED` (la versión y las copias que sí están se conservan): ninguna copia pendiente queda esperando para siempre ni dispara la alerta de copias pendientes.
- **Versiones incrementales** (ADR-013 punto 6): para una copia pendiente, el sincronizador lee el árbol del principal, calcula con la caché del índice del destino qué fragmentos le faltan (los ids son iguales en todos los destinos: misma clave de deduplicación), lee **solo esos** del principal (en su sitio si es un volumen; descargando sus paquetes si no; desbloqueado si el principal cifra, como hoy), los reempaqueta en paquetes nuevos (cifrados para el destino si cifra), sube paquetes y segmento y confirma con el árbol, en ese orden (§12.4). El límite FAT32 no aplica (los paquetes miden ≤ 64 MiB). Tras sus retenciones, puede pedir una compactación (§10.16), que ejecuta este mismo *runtime*.

**Detalle de lo implementado**

- `application::storage::CopySynchronizer` hace una pasada por un destino: entrega sus copias `Pending` leyendo la del **principal** (en su sitio si es un volumen, `local_file`; si es remoto, descargándola a `staging/<id propio>` y borrándola después), aplica después la retención de ese destino, borra los ficheros de copias que se borraron mientras estaba desconectado y los restos de entregas interrumpidas (`remove_orphans`).
- `infrastructure::scheduling::SyncRuntime` la dirige: peticiones por `SyncHandle` ("Entregar ahora", un volumen montado, un destino que vuelve), pasada periódica de 60 s con *backoff* por destino (1 min → 1 h), semáforo de 2 entregas y una por destino, y la *power assertion*.
- `DestinationMonitor` escucha el `VolumeWatcher`: al montarse un volumen, sus destinos pasan a `Connected` (y se pide entregar) y, tras 10 s, lanza las tareas «Al conectarlo» de ese volumen si pasó su intervalo mínimo; al desmontarse, `Disconnected`. Cada 5 min comprueba los destinos remotos.
- Tras cada entrega (`Storing` y sincronizador) se mide el espacio del destino (`CheckSpaceNow` con `SpaceSubject::Destination`, §10.9).
- **Restaurar, verificar y explorar** leen la versión del destino que la tenga (`CatalogReadStore`: primero *Este Mac*, después cada volumen conectado y, para `open`, los remotos). Un destino que no responde (desconectado, un servidor caído, un tiempo agotado) **no** es un destino que dice que no: si ninguna copia se encuentra y alguna falló de forma transitoria, `exists`/`open` devuelven ese error (la UI ofrece reintentar) en vez del `NotFound` de *Este Mac*. `VerifyVersion` comprueba cada copia de un destino conectado; `DeleteVersion` borra cada copia (la de un destino desconectado se borra cuando vuelve). `RebuildCatalog` escanea todos los destinos conectados. Las versiones incrementales se leen con `VersionReader` (§11.1), igual desde cualquier destino que tenga su árbol y sus fragmentos.
- **Versiones incrementales** (issue #35): se encolan como las demás y se entregan con `DedupRepositories::replicate` desde el principal (o, si no se puede leer, desde otro destino con la versión disponible), enviando solo los fragmentos que faltan; con el principal cifrado y bloqueado, la copia sigue pendiente. Detalle en §10.15 («Copias entre destinos»).
- **Candados que se sueltan siempre** (issue #42): tomar un destino en `DestinationLocks` devuelve una guardia RAII (`DestinationLease`) que lo suelta al soltarla, también cuando el futuro que la tiene se abandona (una ejecución cancelada o que supera `run_timeout` suelta el intento donde esté, §10.3) o entra en pánico. La usan el sincronizador, las transferencias, la compactación, las escrituras, copias, reparaciones y comprobaciones de paquetes incrementales. En estas, la guardia del repositorio (`Held`) se arma **antes** de pedir el candado del repositorio y, si se suelta sin `release`, cancela su renovación y lanza una tarea que borra el candado y **después** suelta el destino (así el siguiente no ve borrado su candado recién escrito).
- **La limpieza de restos respeta las entregas en curso** (issue #43): los almacenes de volumen (*Este Mac*, discos, pendrives, NAS) y de SFTP/FTP registran sus entregas en curso (`WritesInFlight`): `store` mientras escribe (la guardia viaja al hilo bloqueante, así que dura lo que dura la escritura aunque se suelte el futuro) y `store_index` desde el índice hasta que termina la entrega de su versión (6 h como mucho: una ejecución que falló entre los dos). `remove_orphans` deja los ficheros cuyo nombre contiene el de una versión en curso de esa carpeta (su temporal `.partial`/`.arka-copy`, su `.sha256`, su índice) y vuelve a comprobar que lo demás sigue siendo un resto justo antes de borrarlo (una entrega que acabó entretanto ya ha colocado su versión). Los restos de verdad (de un cierre o de una entrega cortada) se borran en el momento, sin esperar a que envejezcan. El almacén de la nube ya lo hacía (§11.4).

---

### 10.7 Pipeline de restauración

Lo ejecuta el mismo `RunExecutor` (mismo conjunto de tareas, que el apagado cancela y espera, y los mismos semáforos: un elemento solo toca un servidor mientras tiene su **plaza** —puerto `ServerSlots`—, así que nunca coincide con una copia del mismo servidor; los elementos de una carpeta de este equipo no la necesitan), con cancelación, progreso (`restore://progress`) y log propio (`runs/<restore_id>.log`).

Orden real: `Preparing` de cada elemento (por servidor, en paralelo y con su plaza) → `SafetyBackup` del trabajo **sin plaza** (las copias la necesitan) → por servidor, en paralelo y con su plaza, elemento tras elemento (la BD primero): `Fetching` → `Verifying` → `Restoring` → `Validating` → `Cleanup`.

| Fase | BD | Ficheros |
|---|---|---|
| `Preparing` | Comprueba que la versión sigue `Available` y está en su destino, la conectividad, y que `CreateNew` no pisa una BD existente (o que la de `ReplaceExisting` existe). Los permisos `CREATE`/`DROP` los comprueba la primera sentencia de `Restoring`, antes de escribir datos | Comprueba la conectividad y que se puede escribir en la carpeta de destino (la crea si no existe). Los conflictos se cuentan antes, en `PreviewRestore` |
| `SafetyBackup` | Si está activada: `RunPlanNow` de las tareas de los recursos reemplazados (o la copia que ya esté en curso), espera, y protege las versiones. Si una falla, todos los elementos fallan sin tocar nada | Igual |
| `Fetching` | Destinos que son un volumen de este equipo (`DestinationStore::local_file`): se lee la versión en su sitio. Los demás (§6.11): `DestinationStore::open` en *streaming* a `staging/<id del elemento>` (y en la fase 3, descifrado de `.zip.age`) | Igual |
| `Verifying` | SHA-256 contra el registro y CRC de las entradas **antes** de tocar el destino; al abrir el zip se rechaza cualquier entrada con ruta absoluta, `..`, unidad, barra invertida o un enlace que salga de la raíz (*zip slip*); un nombre que solo Windows no admite no impide abrir la versión (ver «Nombres que Windows no admite», abajo); al **crear** el zip, una barra invertida en un nombre se guarda codificada y un nombre que no cabe hace fallar la copia (§12.2) | Igual |
| `Restoring` | `CreateNew`: `CREATE DATABASE` y ejecución del `.sql` en *streaming* (con `DELIMITER`, comentarios ejecutables `/*! */`, `FOREIGN_KEY_CHECKS=0` y `UNIQUE_CHECKS=0`, en una conexión). `ReplaceExisting`: el volcado ya trae `DROP … IF EXISTS` por objeto, así que se aplica sobre la BD existente (los objetos que no están en el volcado se quedan). `Only(tablas)`: solo las secciones de esas tablas y vistas, según los marcadores del volcado, y los triggers de esas tablas; las rutinas y los eventos no (no son tablas); los `SET` de sesión se ejecutan siempre. Las sentencias `USE`, `CREATE DATABASE` y `DROP DATABASE` se ignoran | Escritura atómica por fichero (temporal → *rename*; por SFTP `posix-rename@openssh.com` o, si falta, borrar + *rename*), conservando las fechas y los permisos, y aplicando la política de conflictos. Al servidor por SFTP o a una carpeta local. Los enlaces simbólicos no se restauran (aviso); un fichero sin permiso de escritura es un aviso, no un fallo |
| `Validating` | Cuenta las filas de cada tabla restaurada (`SELECT COUNT(*)`) y las compara con `table_list` del `manifest.json` (los volcados de Arka lo escriben); en versiones anteriores, el total de filas. Diferencias = avisos | Compara los ficheros escritos y saltados con los de la versión (y con `files` del manifiesto) y los bytes escritos con los de las entradas |
| `Cleanup` | Siempre. Si una `CreateNew` falla o se cancela, borra la BD que creó Arka: solo si `Preparing` vio que no existía **y el restaurador informó de que la creó** (`DatabaseCreation`, marcado justo después de su `CREATE DATABASE` o equivalente). Si alguien la creó entre `Preparing` y `Restoring`, el restaurador se niega a escribir sobre ella, no la marca y la restauración falla sin borrar nada | Siempre: borra la copia del staging; los temporales los borra la propia escritura al fallar o cancelarse |

- Un **error a mitad de `ReplaceExisting`** deja la BD a medias. Por eso la copia previa está activada por defecto, y el resultado muestra el botón **"Deshacer: restaurar la copia previa"** (`GetRestoreDetail.safetyBackup.versionIds`).
- **Nombres que Windows no admite**: una versión se abre igual en todos los sistemas y sus entradas llevan el nombre real, así que desde un Arka en Windows se restaura tal cual en un servidor Linux. Solo al **escribir en un equipo Windows** (carpeta de este equipo o acceso `Local`) cambia de nombre lo que Windows no puede escribir o lee como otra cosa: `< > : " | ? * \` y los caracteres de control (`a:b` sería un *alternate data stream* de `a`), un punto o espacio final (`a.` pisaría `a`) y los nombres reservados (`CON`, `NUL`, `COM1`…, también con extensión). Se codifican con `%XX` (`a:b` → `a%3Ab`, `CON` → `%43ON`), de forma reversible y sin que dos nombres distintos acaben en el mismo (`arka_dedup::local_name`, que también usa `arka-restore`). `FileWriter::renamed` da ese nombre: con él se miran los conflictos, y el elemento termina con un aviso (uno para todos, con un ejemplo). Como última barrera, el escritor local rechaza en Windows cualquier ruta con uno de esos nombres. Las descargas del explorador (§14.12) usan la misma regla.
- **Rutinas, triggers y eventos** se restauran con la BD. Los `DEFINER` cuya cuenta no exista en el destino (`mysql.user`; si no se puede leer, solo vale la cuenta actual) se quitan con aviso. En el volcado nativo, `DEFINER=` se quita solo en la **cabecera** del `CREATE`/`ALTER` (fuera de comillas y antes del cuerpo, como `mysql_restore/definer.rs`): el texto `DEFINER=` dentro de un literal se conserva. Un valor numérico se escribe sin comillas solo si cumple `[+-]?dígitos(.dígitos)?([eE][+-]?dígitos)?`; lo demás (`1-`, `1.2.3`, `e`) se entrecomilla.
- **Cancelación**: se comprueba entre fases, sentencias y ficheros (una sentencia en curso se mata con `KILL`). El elemento en curso cierra su fase como cancelada, ejecuta `Cleanup` y termina `Cancelled`; los preparados también limpian; los pendientes quedan `Skipped`. Un trabajo cuyos elementos ya habían terminado conserva su resultado.
- **Fallos internos y reinicios**: si el pipeline falla o entra en pánico, el ejecutor da por fallidos los elementos pendientes. Al arrancar, los trabajos `Queued` se vuelven a enviar y los `Running` se cierran como fallidos (`Interrupted`).
- **Persistencia**: `restores` (con los elementos en `items_json`) en la migración `0005`, y el historial en `rm_restores` / `rm_restore_servers`, proyectados de los eventos `Restore*`.
- **Versiones incrementales** (ADR-013 punto 7): `Fetching` descarga el **árbol** (o lo lee en su sitio) y, después, solo los **paquetes** que contienen fragmentos de lo seleccionado, en orden de paquete, a una caché del staging (1 GiB como mucho, con las mismas reglas de borrado); en un volumen se leen en su sitio. `Verifying` comprueba el árbol contra su `.sha256` y que todo lo necesario está indexado y presente. El **contenido** se comprueba al escribir: cada fragmento con la suma de su *frame* zstd y su HMAC (si hay clave), y cada fichero con su SHA-256 del árbol antes del *rename* de su escritura atómica; un fichero que no cuadra no sustituye nunca al del destino y el elemento falla con el motivo ("La copia de `a.php` está dañada en *R2 offsite*"). Restaurar solo `config/` de una versión de 400 GB descarga solo sus paquetes. El resto (conflictos, copia previa, validación, plazas) no cambia.

### 10.8 Notificaciones, verificación periódica y reconstrucción del registro

**Notificaciones** (RF-21, `application::ops::notifications`):

- `NotificationCenter` recibe los eventos de dominio (el puente del `EventBus`) y la señal de poco espacio del monitor del repositorio, y decide con las preferencias del usuario (`Settings.notifications`, un interruptor por tipo). Tipos y valores por defecto: **copia fallida** (`RunFailed`) ✓, **restauración fallida o incompleta** ✓, **poco espacio** en el repositorio ✓, **huella SSH o certificado TLS cambiados** (`RunFailed` con `HostKeyMismatch`) ✓, **versión corrupta o desaparecida** (`VersionCorruptDetected` / `VersionMissingDetected`) ✓ y **copia correcta** ✗. Textos en español, con el nombre de la tarea y el servidor.
- *Throttling* (`NotificationThrottle`, puro): la primera de cada tipo sale al momento y abre una ventana de 2 min; las del mismo tipo que llegan dentro se agrupan y salen al cerrarse como **una** ("4 copias más han fallado · Tareas: shop, crm y 2 más"), y mientras dure la tormenta sale como mucho una por ventana.
- Cada notificación se muestra con `tauri-plugin-notification` y llega también a la UI como `app://notification` (que la enseña como aviso con "Ver"). Un **clic** en la del sistema abre la ventana y emite `app://navigate { target }` (`run`, `restore`, `version`, `server` o `settings`): la UI abre el detalle.
- **Webhook** opcional: `POST` JSON a una URL `http(s)` (`{ app, version, host, event, level, title, body, text, count, occurredAt, target }`; `text` sirve para Slack y compatibles), con las mismas notificaciones y el mismo *throttling*, 10 s de *timeout* y sin redirecciones. La URL va **entera al llavero** (suele llevar un token); en los ajustes solo queda su forma visible (`https://hooks.example.com/…`). "Probar" envía `event: "test"`.

**Verificación periódica** (RF-22): `VerificationService` (infraestructura) despacha `VerifyVersion` para cada versión no borrada, la menos recientemente verificada primero y de una en una (baja prioridad: pausa entre versiones y el hash cede el hilo), cuando toca (cada `every_days`, 7 por defecto) dentro de las **horas de poca actividad** de este equipo (01:00–06:00 por defecto; si el fin es menor que el inicio, cruza la medianoche) o cuando el usuario pulsa "Verificar todo ahora" (`StartVerification`). **Nunca a la vez que una copia**: mientras haya ejecuciones activas (el repositorio es el destino de todas) la pasada espera. Una pasada programada que sale de la ventana se interrumpe y sigue en la siguiente; un repositorio desconectado la interrumpe. Al terminar deja un resumen en la actividad (`verification.pass`) y la fecha en `settings.verification_last_pass_at`.

- `VerifyVersion` (`VolumeVerifier`): SHA-256 del fichero contra el del registro → `Available`, `Corrupt` o `Missing` (un volumen desconectado es `unavailable`, no una versión desaparecida). Si la versión está bien y tiene índice al lado, se compara con el de dentro del zip y, si difiere, se **regenera** desde él (temporal → *rename*). `mark_verified` solo emite `VersionVerified` cuando el estado cambia (una pasada semanal de cientos de versiones no llena la actividad).
- Las versiones corruptas o desaparecidas cuentan en `rm_resources.damaged_versions` (migración `0006`): la línea del esquema pasa a **Aviso** y el Registro muestra el estado.
- **Repositorios deduplicados** (ADR-013 punto 7), por destino conectado y en la misma pasada: cada árbol contra su `.sha256` (como un zip); la lista de paquetes contra la caché (presencia y tamaño, una vez por pasada); y una **muestra rotatoria** de paquetes —los verificados hace más tiempo primero, hasta 2 GiB o un 5 % del repositorio por pasada, así que en unas 20 pasadas se releen todos— cuyo SHA-256 tiene que ser su nombre (sin contraseña, también cifrados). Si el destino está en claro o desbloqueado, los fragmentos de esa muestra además se descomprimen y se comprueba su HMAC. Un paquete ausente o que no cuadra emite `DedupRepositoryDamaged { destination, packs }`, marca sus fragmentos como **perdidos** en la caché y pasa a `Corrupt` las copias cuyos árboles los usan (`VersionCorruptDetected`, alerta de §10.10). **Autorreparación**: la siguiente copia de esas tareas vuelve a leer los ficheros afectados (`ChangeDetector` no reutiliza fragmentos perdidos) y, si el origen no ha cambiado, la versión nueva vuelve a estar completa; `RepairDedupRepository` sube los fragmentos perdidos desde otro destino que los tenga y vuelve a verificar las copias. `CheckDedupRepository(readData)` hace la comprobación completa a mano.

**Reparar una versión** (`RepairVersion(versionId)` → `VersionRepairDto`, IPC `repair_version`): el botón **Reparar** de una versión con alguna copia que no se encuentra (`Missing`), dañada (`Corrupt`) o que no se pudo entregar (`Failed`).

1. **Vuelve a mirar** esas copias (solo esas) en los destinos conectados: si el fichero ha vuelto y su SHA-256 es el suyo, la copia vuelve a `Available` sin escribir nada. En un destino remoto, aquí el fichero se descarga y se comprueba (la verificación periódica solo mira que esté).
2. Las que siguen mal, si **otro destino** tiene la versión `Available`, pasan a `Pending` (`BackupVersion::request_redelivery`, que falla si no queda ningún origen) y se pide una pasada del **sincronizador** (§10.6), que comprueba el origen, borra el fichero dañado que quede con ese nombre —nunca antes de tener un origen comprobado— y la escribe con la escritura atómica de siempre. Con el destino desconectado, espera a que vuelva. Al guardarla, si no queda ninguna copia mala, `VersionVerified` resuelve la alerta "Versión dañada".
3. Si **no queda ninguna copia sana** (`unrecoverable`), no se toca nada: Arka no puede rehacer una copia del pasado. La interfaz lo explica y ofrece dos salidas: **Hacer copia completa** (`RunPlanNow`: una versión nueva desde el origen; la que falta, si no queda ningún fichero suyo y no está protegida, pasa al histórico) o **Continuar sin ella** (`DeleteVersion`: queda en el registro como eliminada y su alerta se resuelve; una protegida hay que desprotegerla antes). Una copia solo cuenta como perdida si se ha podido mirar: con un destino que no responde, o que responde pero no se deja leer (`unreachable`), con el único origen sano desconectado (`awaySources`) o cifrado y bloqueado (`lockedSources`) no se da por perdida: se nombra lo que hay que conectar o desbloquear. Al volver un destino, el sincronizador hace además una pasada por los demás con copias pendientes, porque puede ser su origen.

Una copia en un destino que la tarea ya no usa no se repara (`notTargets`). Botón en el Registro (detalle y menú de la versión) y en las versiones del detalle de una tarea y del panel del recurso.

**`RebuildCatalog`** (RF-25, `PreviewRebuildCatalog` para la vista previa): `VolumeScanner` recorre `<servidor>/<tarea>/<versión>.zip` (y `<versión>.tree.zst[.age]`, las versiones incrementales: su árbol es su índice, ADR-013; cifrado, su entrada de `.arka/catalog.json` o el árbol si el destino está desbloqueado; además reconstruye la caché del índice de ese destino desde sus segmentos) y describe cada versión con su **índice de al lado** (§12.3: id de la versión, ejecución, tarea, servidor, fechas, tamaños, contenido) o, si no lo hay, con su `manifest.json` y su `.sha256` (sin `.sha256`, calcula el SHA-256). Un destino SFTP o FTP sin `.arka/catalog.json` (o con uno que no se puede leer) se recorre igual, con la misma descripción de cada versión (§16.2). El escaneo informa también de los destinos que **no pudo mirar** (desmontados, caídos, con error): sus versiones no se dan por desaparecidas, se conserva lo que el registro dice de ellas (sin copias en el registro tampoco se marca nada mientras algo quedara sin mirar); un destino ausente nunca degrada versiones sanas. Una versión que vuelve se marca verificada **en la copia encontrada** (su destino), no en la primaria, y una cuyo índice nombra una tarea borrada no se le asigna (cae a su carpeta o queda sin asignar). Después compara con el registro:

- **añade** las versiones que no conoce, a la tarea que nombra su índice o su manifiesto o, si no existe, a la tarea cuya carpeta las contiene (tras importar la configuración, las tareas conservan su carpeta); conserva el id de la versión del índice si está libre;
- **marca como desaparecidas** las del registro cuyo fichero ya no está, y **recupera** las desaparecidas que vuelven con el mismo SHA-256;
- deja fuera las que no tienen tarea ("importa antes la configuración") y lista las que no se pueden leer;
- nunca toca las borradas (histórico). El escaneo va **fuera** de la transacción; los cambios, en una sola. Ejecutarlo dos veces no cambia nada la segunda.

**Límite de concurrencia por servidor**: `Settings.server_concurrency` (`serverId → límite`, solo los distintos del valor por defecto) llega a `ExecutorLimits.per_server`; el semáforo de cada servidor usa su límite y cambia en caliente con `UpdateSettings`. **Días de los logs por ejecución**: `Settings.run_log_retention_days` (90 por defecto, 1–3650); la rotación diaria los lee y purga al momento cuando cambian.

### 10.9 Espacio libre en servidores y destinos

Responde a: *¿se va a quedar sin disco algún servidor?* y *¿cabe la próxima copia en este destino?* Amplía el aviso de poco espacio del repositorio de este Mac (§10.8) a todo lo que Arka conoce.

**Cómo se mide** (puerto `SpaceProbe`, uno por familia; nunca con una cadena pasada a un *shell*):

| Dónde | Cómo | Si no se puede |
|---|---|---|
| Servidor con SSH y permiso para ejecutar (`can_exec`) | `df -Pk -- <ruta>` con argumentos fijos (`RemoteCommand`, §11.6), para cada ruta que importa: las raíces de sus tareas de ficheros, su *home* y, si la BD está en el mismo host, su carpeta de datos (`SELECT @@datadir` en MySQL/MariaDB, `SHOW data_directory` en PostgreSQL si el usuario tiene permiso) | Servidor Windows o sin `df`: se prueba la extensión SFTP |
| Servidor con SFTP sin ejecución | extensión `statvfs@openssh.com` de OpenSSH | "El servidor SFTP no informa del espacio" |
| Servidor con FTP/FTPS | `AVBL <ruta>` si el servidor lo anuncia en `FEAT` | "El servidor FTP no informa del espacio" |
| Servidor con solo acceso a BD (sin SSH) | — | "Solo hay acceso a la base de datos: añade SSH para vigilar el disco" |
| *Este Mac* y destinos de volumen (disco, pendrive, NAS montado) | `statvfs` del volumen | volumen desconectado: se conserva la última medida con su fecha |
| Destino SFTP / FTP | como en los servidores | igual |
| Destino WebDAV | `PROPFIND` de `quota-available-bytes` y `quota-used-bytes` (RFC 4331) | "El servidor WebDAV no informa de la cuota" |
| Destino S3-compatible | no hay espacio libre: se compara lo que ocupa Arka (suma de sus copias) con el **espacio máximo** del destino (§6.11.3, opcional) | sin cuota: solo se muestra lo que ocupa |
| Google Drive, Dropbox, OneDrive | la cuota de la cuenta (`about.storageQuota`, `users/get_space_usage`, `drive.quota`) | — |

**Cuándo**: al probar un acceso o un destino, antes de cada copia (en `Preparing`, que ya comprueba el staging y el principal) y de cada restauración en un servidor, después de cada entrega a un destino, y periódicamente: cada **30 min** los servidores en línea y los destinos remotos, y cada **60 s** los volúmenes (sale gratis). La medida periódica de un servidor **reutiliza** la conexión si hay una abierta y respeta su plaza (`ServerSlots`), así que nunca compite con una copia. Un servidor `Offline` no se mide. Se puede **desactivar** por servidor o destino (`SetSpaceWatch`): entonces no se abre ninguna conexión para esto.

**Niveles** (servicio de dominio puro `SpaceAssessor`, con la política `LowSpacePolicy`):

- `Ok`, **`Low`** (por defecto, menos del **10 %** o de **5 GB** libres) y **`Critical`** (menos del **5 %** o de **1 GB**); `Unknown { reason }` si no se puede medir. Los umbrales son generales (`Settings.space`) y se pueden cambiar por servidor o destino.
- **La próxima copia no cabe** (solo destinos y este Mac): para cada destino, el tamaño de la próxima versión de cada tarea que guarda en él se estima con su última versión × 1,2 (o con la estimación de `Preparing` si nunca se copió). Si la suma de las que tocan en las próximas 24 h no cabe, el destino pasa a `Low` aunque esté por encima del umbral, con el mensaje "La próxima copia de *shop* (~2,1 GB) no cabe: quedan 1,4 GB".
- **Histéresis**: para volver a `Ok` hay que superar el umbral en un 2 % más, así una medida que oscila no genera avisos en bucle.
- Solo los **cambios de nivel** que tocan `Low` o `Critical` son eventos de dominio (`SpaceLevelChanged { subject, path, from, to, free, total, shortfall }`; `to = Unknown` cuando una ruta deja de vigilarse), como en los contenedores (§6.8). Las medidas en sí son el read model `rm_space`, no historial: lo alimenta `SpaceObserved` (una observación completa de un sujeto, que no va a la actividad ni abre alertas), como `ContainerInventoryObserved`. Una observación sin cambios que el usuario vea (mismo nivel y motivo, y el libre movido menos de un 1 % del volumen o de 100 MB) solo se guarda cada **15 min**, para que la fecha siga fresca sin llenar el outbox.

**Detalle de lo implementado**

- **Dominio** (`domain::ops::space`): `SpaceWatch` (un agregado por sujeto: `Server`, `ThisMac` o `Destination`, con `enabled`, el umbral propio y el último nivel y medida de cada ruta, que la histéresis necesita), `LowSpacePolicy` (`SpaceThreshold { percent, bytes }`, `0` desactiva un lado; el crítico nunca es más laxo que el aviso) y `SpaceAssessor` (puro). **Histéresis**: para salir de un nivel el libre tiene que superar su umbral en un 2 % **del volumen** (o un 2 % del umbral en bytes cuando el protocolo no da el tamaño, como `AVBL`). Una ruta que no se puede medir **conserva** su último nivel y medida, con el motivo (`databaseOnly`, `noFileAccess`, `sftpNotReported`, `ftpNotReported`, `disconnected` o `failed` con su mensaje). Desactivar la vigilancia olvida las rutas (sus alertas se resuelven).
- **Qué rutas** (`SpaceMeasurer`): las raíces de las tareas de ficheros del servidor (del repositorio de tareas, no del read model), `~` (la carpeta de inicio del acceso) y la carpeta de datos de cada BD del mismo host (sin túnel, o con un túnel cuyo host es el del servidor). **Cómo**: `Local` si el servidor es este equipo; si tiene SFTP, `df -Pk -- <ruta>` cuando la capacidad del acceso dice `can_exec` (la de §6.14) y, si `df` no puede responder (sin `df`, Windows, un `internal-sftp` que se traga el comando), la extensión `statvfs@openssh.com`; si tiene FTP, `AVBL`. Solo un problema de la ruta (no existe, sin permiso) es una respuesta de `df`; lo demás pasa a la extensión.
- **La próxima copia no cabe** (este Mac): las tareas habilitadas con ejecución en las próximas 24 h; su próxima versión se estima con la media de sus versiones guardadas × 1,2 (o el tamaño del origen × 1,2 si nunca se copió). Si la suma no cabe, al menos `Low` y se nombra la mayor.
- **Cuándo, de verdad**: *Este Mac* en cada pasada del monitor del repositorio (60 s; sustituye al antiguo aviso de poco espacio del repositorio, que ya no existe aparte); cada servidor que no está `Offline`, cada 30 min (`SpaceMonitor`, la primera pasada 90 s tras arrancar) y tras un `TestAccess` correcto de un acceso de ficheros, siempre con `CheckSpaceNow`: comprueba la vigilancia y la salud, **toma la plaza** del servidor (espera hasta 20 s; si una copia o una restauración la tiene, responde `server_busy` y se reintenta en la siguiente pasada) y nunca conecta con la vigilancia desactivada o el servidor `Offline`. Dos observaciones del mismo sujeto a la vez (el monitor y "Comprobar ahora") se reintentan sobre la versión guardada.
- **Restaurar**: `PreviewRestore` devuelve, por elemento, `freeBytes`, `spacePath` (la carpeta medida: el destino o su padre existente más cercano; en una BD, su carpeta de datos) e `insufficientSpace`; `Preparing` falla con `InsufficientSpace` ("Se escribirán X y quedan Y en /ruta") si no cabe. Un elemento de ficheros con una selección solo lo comprueba el asistente (su tamaño exacto se conoce al abrir la versión). La medida de una restauración **no** toma la plaza (la restauración ya la tiene) y no cuenta como observación.
- **Actividad**: los cambios de nivel en la categoría `health` (servidores) o `system` (este Mac y destinos), y `SpaceWatchChanged` en `config`.
- **Destinos**: `CheckSpaceNow` mide `SpaceSubject::Destination` con las sondas de `SpaceProbes`: un volumen con la sonda `Local` (`statvfs`) donde está montado ahora; un destino SFTP con `statvfs@openssh.com` y uno FTP con `AVBL`, en la raíz del repositorio (acceso resuelto con los `SecretRef` del destino). "La próxima copia no cabe" se calcula por destino con las tareas que lo usan. `Storing` y el sincronizador miden después de cada entrega. OAuth llega con sus destinos. **S3 y WebDAV** (fase 3): un destino S3 no tiene espacio libre que medir: con espacio máximo (§6.11.3) la medida es la de la cuota (lo ocupado frente al máximo); sin él, la ruta queda "no disponible" con el motivo `objectStorage` ("fija un espacio máximo"). Un destino WebDAV mide la cuota de la colección (`PROPFIND` de `quota-used-bytes` y `quota-available-bytes`, RFC 4331; los valores negativos de Nextcloud son "sin límite") y, si no la da, `webDavNotReported`.

**Qué pasa con cada nivel**:

- **Servidor** `Low`/`Critical`: insignia de disco en su nodo y aviso en su panel (§14.3). No cambia sus tareas: una copia **no llena el disco del servidor** (se construye en este Mac). Lo que sí lo llena es **restaurar**: el asistente (§14.9) compara el tamaño a escribir con el libre del destino y avisa ("Se escribirán 6,2 GB y quedan 4,1 GB en /var/www"), y `Preparing` de la restauración falla con `Permanent(InsufficientSpace)` si no cabe.
- **Destino** `Low`/`Critical`: anillo de espacio en ámbar o rojo y la línea Mac → destino en *Aviso*. Si el destino es el **principal** de una tarea y la copia no cabe, la ejecución falla en `Preparing` (no a mitad) con un mensaje accionable ("Sin espacio en *Backup SSD*: faltan ~3,1 GB → Revisar retención"); si es una **copia**, queda pendiente.
- En todos los casos: una entrada en la actividad ("web-01: queda un 4 % libre en / (3,1 GB de 80 GB)" y "web-01 vuelve a tener espacio en /"), una alerta en el centro de notificaciones (§10.10) y la notificación del sistema `lowSpace` (la misma preferencia de §10.8, ahora también para servidores y destinos).

### 10.10 Centro de notificaciones

Guarda **lo que necesita atención**, a diferencia del registro de actividad (§8.2), que lo guarda todo. Es la vista de §14.14 y la campana de la barra superior.

- **Alerta** (`Alert`, agregado pequeño del contexto *Ops*): `{ id, kind, severity (Info | Warning | Critical), subject (servidor, destino, tarea, ejecución, restauración, versión o contenedor), title_key, params, first_at, last_at, count, state: Open | Resolved { at, by: Auto | Manual }, read_at? }`.
- **Qué la abre** (un `AlertPolicy` puro decide a partir de los eventos de dominio):

| Tipo | Se abre con | Se resuelve sola con |
|---|---|---|
| Copia fallida | `RunFailed` (tras agotar los reintentos) | la siguiente `RunSucceeded` de esa tarea |
| Restauración fallida o incompleta | `RestoreFailed` / `RestorePartiallySucceeded` | — (se resuelve a mano) |
| Servidor caído | `ServerHealthChanged → Offline` que dura más de **5 min** (para no avisar de un corte de segundos) | vuelve a `Online` |
| Huella SSH o certificado cambiados | `RunFailed` con `HostKeyMismatch` | `TrustHostKey` |
| Destino desconectado | `DestinationDisconnected` de un destino **remoto** o de un principal que dura más de 5 min (un pendrive desenchufado es normal: solo si tiene copias pendientes de más de **3 días**) | `DestinationConnected` |
| Destino con error | credenciales rechazadas, FAT32 con más de 4 GB, cuota llena, huella cambiada, transferencia detenida (§6.11.2) | la siguiente entrega correcta (o la transferencia terminada) |
| Destino en su espacio máximo | `DestinationQuotaExceeded` (§6.11.3) | `DestinationQuotaRestored`, quitar el límite |
| Copias pendientes demasiado tiempo | una copia `Pending` de más de 3 días | se entrega |
| Copia a un destino fallida | `VersionCopyFailed` | se entrega |
| Poco espacio | `SpaceLevelChanged → Low/Critical` (§10.9) | vuelve a `Ok` |
| Versión corrupta o desaparecida | `VersionCorruptDetected` / `VersionMissingDetected` | se verifica de nuevo bien o se borra |
| Cuota de retención superada | `RetentionQuotaExceeded` | la retención la cumple |
| Contenedor con problemas (con monitorización `Always`) | detenido con error, *unhealthy*, bucle de reinicios, Docker inaccesible | vuelve a estar en marcha y sano |
| Verificación con problemas | una pasada con versiones dañadas | ver "versión corrupta" |
| Copia programada perdida | un *misfire* con `Skip` | — |
| Copias incrementales sin clave (ADR-013) | `RunFailed` con `DedupKeyMissing` | la clave vuelve al llavero (`adopt_from`) o `StartFreshDedupKey` |
| Otro equipo usa el destino (ADR-013) | `RunFailed` con `RepositoryInUse` | la siguiente copia correcta en ese destino |
| Repositorio incremental dañado (ADR-013) | `DedupRepositoryDamaged` | `RepairDedupRepository` o una verificación sin daños |

- **Agrupación**: mientras una alerta del mismo tipo y del mismo sujeto esté abierta, una repetición solo suma `count` y actualiza `last_at` ("Copia fallida · shop · 4 veces desde ayer 03:15"), y vuelve a marcarla como no leída.
- **Persistencia**: tabla `alerts` y read model `rm_alerts`; las resueltas se conservan **90 días** y nunca se borran las abiertas. El estado se reconstruye desde el outbox, así que una reinstalación con el registro recuperado (§16.2) no pierde lo pendiente.
- **Relación con las notificaciones del sistema** (§10.8): el centro registra **siempre**, aunque la notificación del sistema o el webhook de ese tipo estén desactivados; esas preferencias solo deciden qué se avisa además fuera de la app. Una alerta que se abre o se repite es la que dispara la notificación (con el mismo *throttling*). El **webhook** se valida al guardarlo y al probarlo: solo `http(s)` y nunca una dirección `link-local` (169.254, los metadatos de una máquina en la nube), multicast, *broadcast* ni `0.0.0.0`. Este equipo y la red local sí valen: la URL la escribe el usuario y ntfy, Home Assistant o n8n suelen vivir ahí. Al **importar** una configuración, un webhook que no vale se deja fuera con un aviso en el log: nunca deshace la importación (§16.2).
- **Eventos**: `AlertRaised`, `AlertRepeated`, `AlertResolved`, `AlertsRead` y `AlertsCleared` ("Limpiar resueltas" y la purga de 90 días). No van a la actividad (ya están allí los hechos que las causan).

**Detalle de lo implementado**

- **Dominio** (`domain::ops::alerts`): `Alert` (`raise`, `repeat` —suma una vez, actualiza los valores y la gravedad, y vuelve a no leída—, `resolve(Auto | Manual)` y `mark_read`) y `AlertPolicy`, **pura y con estado** (desde cuándo está caído un servidor, si la ejecución en curso de una tarea superó la cuota, los problemas de cada contenedor por nombre, las copias pendientes por destino), que traduce cada evento en señales `Open`, `Resolve` o `ResolveServer`. **Sujeto** (`AlertSubject`): servidor, tarea (`Plan`), restauración, versión, contenedor (servidor + nombre), ruta medida (`Space`: sujeto + ruta) o destino; la agrupación es por tipo y sujeto (un índice único sobre las abiertas en `alerts`). Los parámetros guardan los nombres tal como eran (`planName`, `serverName`, `message`, `path`, `free`, `total`, `needed`, `shortfallPlan`…) y los ids de sus acciones (`runId`, `restoreId`, `versionId`, `serverId`, `planId`); el título es la clave i18n `alerts.kind.<tipo>`.
- **Reglas que la tabla no dice**: una copia fallida y la cuota son de la **tarea** (se resuelven con la siguiente `RunSucceeded`; la cuota, solo si en esa ejecución no volvió a superarse); la huella cambiada se resuelve con `ServerUpdated` (`TrustHostKey` lo emite) o con una copia correcta de ese servidor; borrar una tarea resuelve sus alertas y quitar un servidor, todas las suyas; una versión dañada se resuelve con `VersionVerified` o `VersionDeleted`; el disco, cuando su ruta vuelve a `Ok` o deja de vigilarse; los contenedores solo con `Always` (pasar a otro modo resuelve los de ese servidor), con una alerta por contenedor que se actualiza cuando cambia el problema (detenido con error, OOM, `dead`, *unhealthy* o bucle de reinicios, que deja de contar 10 min después de detectarse) y una por servidor para "Docker no responde". Al arrancar, los servidores `Offline` cuentan desde ese momento (sin repetir la alerta si ya estaba abierta). Destinos: `DestinationDisconnected` abre `destinationDisconnected` a los 5 min si el destino es remoto o el principal de alguna tarea (un pendrive, solo si tiene copias pendientes de más de 3 días) y `DestinationConnected` la resuelve; `DestinationError` abre `destinationError` (se resuelve al conectar o con la siguiente entrega correcta); `VersionCopyFailed` abre `copyFailed` (se resuelve con la siguiente entrega a ese destino); `VersionCopyPending`/`Stored`/`Failed`/`Deleted` alimentan `copiesPending`; quitar un destino resuelve sus alertas. Al arrancar, los destinos desconectados y las copias pendientes se vuelven a sembrar. Los parámetros llevan `destinationName`. `missedSchedule` sigue sin eventos.
- **Aplicación**: `AlertEngine` (escucha el `EventBus` después de la proyección y el paso del tiempo cada 10 s; despacha `ApplyAlertSignals`, que repite o abre y resuelve en una transacción) y el `NotificationCenter`, que ya no clasifica los hechos: notifica `AlertRaised` / `AlertRepeated` (con el *throttling* de §10.8 y la notificación apuntando a la alerta, `target = alert`) y, aparte, las copias correctas si el usuario las quiere. Los tipos sin preferencia propia (servidor caído, contenedores, cuota, destinos) solo van al centro.
- **Lectura**: `ListAlerts(filter, page)` (abiertas o todas, no leídas, tipos, gravedades, servidor, grupo, tarea, destino y búsqueda en nombres y motivo; resueltas de los últimos 90 días; más recientes primero) y `GetAlertSummary` (no leídas, no leídas críticas, abiertas y abiertas por gravedad), sobre `rm_alerts`, que se proyecta **solo** de los eventos de alerta y se reconstruye desde el outbox.

### 10.11 Prueba de restauración

> Responde a: *¿estas copias sirven de verdad?* La verificación (§10.8) dice que el fichero no se ha corrompido; la prueba de restauración dice que se puede **recuperar**.

- **Qué hace** (servicio `RestoreDrill`, en el mismo ejecutor y con su propio semáforo de 1, nunca a la vez que una copia del mismo destino):
  - **BD**: convierte la versión a una SQLite temporal con el `DumpConverter` del explorador de datos (§14.13) y compara, tabla a tabla, el número de filas con `db_tables.rows` del índice de la versión (§12.3); para MySQL/MariaDB y PostgreSQL, si el usuario indica un **servidor de pruebas** (opcional, por tarea o general), la restaura de verdad en una BD temporal `arka_drill_<id>` y la borra al acabar.
  - **Ficheros**: extrae una **muestra** (el 5 % de los ficheros, con un mínimo de 50 y todos si son pocos, elegidos al azar pero siempre incluyendo los más grandes) a una carpeta temporal y comprueba el SHA-256 de cada uno contra el índice.
  - Todo en el staging, con comprobación previa de espacio, y se borra siempre al terminar.
- **Cuándo**: cada **30 días** por tarea por defecto (configurable, o desactivado), en las horas de poca actividad de la verificación, la versión más reciente; y a mano con "Probar restauración" en una versión del Registro.
- **Resultado**: `VersionDrilled { version, outcome: Passed | Failed { reason }, checked, duration }`; la versión muestra "Restauración probada hace 3 días ✓" en el Registro y en la línea temporal del panel; un fallo abre una alerta crítica (§10.10) "La copia de *shop* del 26/11 no se pudo restaurar".
- **Versiones incrementales**: la misma muestra de ficheros, leída de los fragmentos (§10.7) y comprobada contra el árbol; con un servidor de pruebas no cambia nada (solo hay BD en zip). *Implementado* (issue #36): detalle en §10.15.
- **Pruebas**: una versión buena pasa, una con una tabla truncada o un fichero cambiado falla, el temporal se borra también al cancelar, y no coincide nunca con una copia en curso.

**Detalle de lo implementado** (`domain::drill`, `application::drill`, `infrastructure::drill`, `app/src/drill_runtime.rs`, migración `0018`)

- **Dominio**: `RestoreDrill` (el registro de una prueba que terminó, con id `DrillId`) y su evento `VersionDrilled { drill, version, version_created_at, plan, server, trigger (scheduled | manual), method (sqlite | testServer | fileSample | archive), outcome: Passed | Failed { reason } | Skipped { reason: destinationLocked | insufficientSpace | versionUnavailable }, checked, total, reduced, duration_ms }`. Una prueba **cancelada no deja registro**. Servicios puros: la muestra (`choose_sample`: 5 %, mínimo 50, todos si hay pocos; una quinta parte son los ficheros más grandes y el resto al azar con una semilla, la del id de la prueba), la comparación de filas (`compare_tables`, que no compara las tablas con los datos excluidos de la copia), la cadencia (`DrillCadence`, `PlanCadence` heredar | nunca | cada N días, `is_due`: una prueba saltada se reintenta al día, no al cabo de la cadencia) y el servidor de pruebas (`TestServerChoice`, `check_test_server`: **nunca el servidor de la tarea**; la base temporal `arka_drill_<12 hex>`).
- **Prueba** (`DrillPipeline`): si el destino cifrado está bloqueado (§16.1) se **salta** (`destinationLocked`, sin alerta); espera mientras una copia **escribe en un destino que tiene la versión** (nunca a la vez), comprueba el espacio del staging (la base SQLite estimada como el explorador, o la muestra, más la copia de la versión si no está en un volumen local) y lo lee **en su sitio** o lo copia a `staging/<id de la prueba>`. BD: con servidor de pruebas (el de la tarea o el general, del mismo motor y distinto del de la tarea) restaura de verdad con los *restorers* de la restauración (`CreateNew`, con la **plaza** del servidor), cuenta las filas y **borra** la base; sin él, convierte con el `DumpConverter` del explorador a `staging/<id>/drill.sqlite`. En los dos casos compara las filas de cada tabla con `db_tables.rows` del índice (o con el manifiesto en versiones anteriores). Ficheros: extrae la muestra a `staging/<id>/sample-*` y compara el SHA-256 de cada uno (`FileDigester`) con el índice. Sin índice, o con un motor sin conversor, **comprobación reducida**: lee todas las entradas del zip hasta el final (su CRC), `reduced = true`. Todo se borra **siempre** (también al fallar o cancelar); una entrada del diario (`drill_journal`), escrita antes de tocar nada, permite a la **purga del arranque** borrar la carpeta y la base de pruebas de una prueba que murió con Arka. El índice de una versión que solo está en un destino remoto no se lee en este equipo: esa prueba es reducida.
- **Cuándo** (`DrillScheduler`, cada minuto con la hora local): dentro de las horas de poca actividad de la verificación (`Settings.verification`), la tarea cuya cadencia toca (30 días por defecto; general y por tarea, o nunca), la de prueba más antigua primero, con su **última versión disponible**; una prueba programada a la vez. A mano, `StartDrill` en cualquier versión disponible (la que ya está en cola o en marcha conserva su id). El *runtime* (`TokioDrillRuntime`) tiene su **propio semáforo de 1**, la cancelación por prueba y el apagado ordenado (cancela y espera a la limpieza).
- **Resultado**: `VersionDrilled` va al *outbox* con el registro en `drills` (una transacción). Se proyecta en `rm_drills` (historial con los nombres) y el Registro lo enseña en cada versión ("Probada hace 3 días", "Prueba fallida", "Prueba sin hacer", "Comprobación reducida", o "Probando…" con la fase mientras corre, del `GetDrillStatus` en memoria) y en el detalle (método, lo comprobado, las diferencias, el historial y "Probar restauración" / "Detener la prueba"). La línea temporal del panel del recurso marca con un escudo verde o rojo las versiones probadas. Un fallo abre la alerta crítica **`drillFailed`** ("La copia de *shop* del 26/11 no se pudo restaurar", sujeto: la versión), que resuelve la siguiente prueba correcta o borrar la versión; una prueba saltada no abre nada. La actividad la anota en la categoría *Restauración* (`drill.passed`, `drill.failed`, `drill.skipped`) y el informe periódico (§10.14) añade su sección de pruebas (correctas, fallidas, sin hacer, reducidas y las fallidas con su motivo).
- **MongoDB y Redis**: se comprueban como archivo (método `archive`: se lee el volcado entero hasta el final). No se restauran en un servidor de pruebas: `mongorestore` en una base temporal exigiría renombrar cada colección del archivo (`--nsFrom`/`--nsTo`) y comprobar que no toca otra base, y un RDB de Redis solo se carga reiniciando el servicio, que Arka no hace (§11.7). Queda pendiente.
- **Ajustes**: activar, cada cuántos días, el servidor de pruebas general y, por tarea, su frecuencia y su servidor de pruebas, con la última prueba y la próxima (`GetDrillSettings`, `UpdateDrillSettings`, `SetPlanDrill`, en la auditoría de configuración). Los ajustes generales viven en `settings` (clave `drill`) y los de cada tarea en `drill_plan_settings`.

### 10.12 Scripts antes y después de la copia

- Cada tarea puede tener un **comando previo** y uno **posterior** (`BackupOptions.hooks: { before?: HookCommand, after?: HookCommand }`), ejecutados en el servidor por SSH (`RemoteCommand`, §11.6) o en este equipo para el acceso `Local`.
- `HookCommand { program, args: Vec<String>, timeout (≤ 10 min, por defecto 60 s), on_failure: AbortRun | WarnAndContinue }`: programa y argumentos **separados**, nunca una cadena pasada a un *shell* (si el usuario necesita un *shell*, lo escribe explícitamente: `sh -c '…'`, y el editor lo avisa). Variables disponibles en los argumentos: `{plan}`, `{server}`, `{run_id}` y, en el posterior, `{outcome}` (`succeeded` | `failed` | `cancelled`).
- El **previo** se ejecuta al final de `Preparing`; si falla con `AbortRun`, la ejecución termina `Failed` sin extraer. El **posterior** se ejecuta **siempre** que el previo se haya ejecutado (también si la copia falla o se cancela), para que un "modo mantenimiento" nunca se quede puesto.
- La salida (limitada a 64 KB) va al log de la ejecución, nunca a la actividad; los secretos no se pueden poner en los argumentos (el editor rechaza lo que parezca una contraseña y recomienda leerla en el servidor).
- Cambiar los scripts de una tarea queda en la auditoría de configuración, porque ejecutan código en un servidor.

**Detalle de lo implementado**

- **Dominio** (`tasks::hooks`): `HookCommand::new` valida el programa (sin espacios, sin `-` inicial, sin caracteres de control), hasta 32 argumentos de 2 KB, el tiempo (1 s–10 min) y las variables (`{outcome}` solo en el posterior; una `{variable}` desconocida es un error). `find_secret` rechaza `nombre=valor` con un nombre de secreto (`password`, `pwd`, `token`, `secret`, `api_key`, `auth`…, también `MYSQL_PWD` o `PGPASSWORD`), un valor detrás de `--password`/`--token`, `-pS3cret` (pero no `-p5432` ni `-prune`), URLs con `usuario:contraseña@`, `Bearer …` y prefijos de tokens conocidos (`ghp_`, `xoxb-`, `sk-`, `AKIA`). `PlanHooks` vive en `BackupOptions` y `check_hooks_on_server` exige un acceso SFTP o `Local` (`CreatePlan`, `UpdatePlan`). Cambiar los scripts emite `PlanHooksChanged { before?, after? }` con el comando tal como se muestra (auditoría).
- **Ejecución** (`daily::hooks::HookRunner` sobre `RemoteCommands`): el acceso SFTP del servidor (o `Local`) en el momento de ejecutarse, con `ExecLimits { timeout, max_output: 64 KB }`; nunca a través de un *shell*. La salida va línea a línea al log de la ejecución y nunca a la actividad.
- **En el *pipeline***: el previo se ejecuta dentro de `Preparing`, tras comprobar el espacio; con `AbortRun` un fallo es `Permanent(HookFailed)` (no se reintenta, para no repetir el script) y no se extrae nada; con `WarnAndContinue` es un aviso de la versión. El posterior se ejecuta al terminar **cada intento** en el que se ejecutó el previo —correcto, fallido, cancelado o abandonado por el tiempo máximo— con un *token* propio y `{outcome}`; su fallo solo deja un aviso en el log, sea cual sea su política, porque la copia ya está hecha (o ya falló). Sin `HookRunner` una tarea con scripts falla en `Preparing` (`HookUnavailable`).
- **"Probar"** (`TestHook`): ejecuta el script una vez con valores de ejemplo (`{run_id}` = `test`, `{outcome}` = `succeeded`) y devuelve código, salida, duración y si superó el tiempo.
- **Se guardan** con las opciones de la tarea (`options_json`: `hook_before`, `hook_after` y `conditions`, ausentes en las filas anteriores).
- **Exportar e importar** (§9.5): los scripts viajan en `<hooks>` de cada tarea (programa, argumentos, tiempo y política: no llevan secretos, el dominio los rechaza) y las condiciones en `<conditions>` de la tarea y de los ajustes (con `wake-for-copies`).

### 10.13 Condiciones de ejecución

- Por tarea, con valores generales en Ajustes (`RunConditions`): **solo con corriente** (no copiar con batería; por defecto activado en portátiles), **no en redes de uso medido** (macOS `NWPath.isExpensive`/`isConstrained`; Windows `NetworkCostType`), y **solo en estas redes** (lista de SSID, opcional).
- Si no se cumplen al disparar, la ejecución queda **aplazada** (no fallida): se reintenta cada 5 min hasta que se cumplan o hasta la siguiente programación, y la línea muestra "Esperando corriente" o "Esperando otra red". "Copiar ahora" pregunta si se quiere copiar igualmente.
- **Despertar el equipo**: con la opción activada, Arka programa un despertar 2 min antes de la siguiente copia (`IOPMSchedulePowerEvent` en macOS, con el permiso que pida el sistema; temporizadores de despertar en Windows con `SetWaitableTimer`). Si el sistema no lo permite, Ajustes lo dice.
- Puerto `PowerConditions` (`on_battery()`, `network_cost()`, `schedule_wake(at)`), con *fakes* en las pruebas.

**Detalle de lo implementado**

- **Dominio** (`tasks::conditions`): `RunConditions { ac_power_only, avoid_metered, ssids (≤ 16) }` y `check(PowerState)` (batería, luego coste, luego red). Lo desconocido nunca bloquea, salvo la red Wi-Fi cuando hay lista: un equipo que no sabe en qué red está (o va por cable) no está en una permitida. Los valores generales (por defecto, solo "con corriente", que sin batería no hace nada) viven en `DailySettings`; `BackupOptions.conditions` los sustituye por los de la tarea.
- **Planificador**: `Scheduler::with_conditions(gate, deferred, observer)`. Si al disparar algo no se cumple, el disparo se guarda en `DeferredRuns` (en memoria: un reinicio lo olvida y decide el siguiente disparo) con su hora original, el motivo, la siguiente comprobación (+5 min) y su límite (el siguiente disparo, que lo sustituye). Cada *tick* descarta los aplazados de tareas que ya no están o cuyo límite pasó y lanza, con su **hora original**, los que ya se cumplen. La pausa (§14.15) también los detiene. "Copiar ahora" no pasa por la puerta (la UI pregunta antes con `CheckRunConditions`) y una copia manual borra el aplazado de su tarea. `ListDeferredRuns` y la invalidación `['deferred']` dan a la línea y a la lista de tareas su "Esperando corriente" / "Esperando otra red".
- **Despertar** (`WakePlanner`, cada 60 s): con el ajuste activado, un único despertar 2 min antes del siguiente disparo; se cancela al desactivarlo y al cerrar Arka.
- **Adaptadores** (`HostPowerConditions` sobre `arka-platform`, el único crate con `unsafe`, [ADR-012](adr/0012-ffi-del-sistema-en-un-crate-aparte.md)): macOS — IOKit (`IOPSCopyPowerSourcesInfo`; `IOPMSchedulePowerEvent`, que **exige permisos de administrador**: sin ellos Ajustes lo dice), Network.framework (`nw_path_is_expensive`/`_is_constrained`) y CoreWLAN (el SSID necesita el permiso de ubicación desde macOS 14); Windows — `GetSystemPowerStatus`, WinRT (`NetworkCostType`, `Roaming`, `OverDataLimit`, `GetConnectedSsid`) y `SetWaitableTimer` con reactivación (`ERROR_NOT_SUPPORTED` si el plan de energía no lo permite). En otros sistemas todo es "desconocido".

### 10.14 Informe semanal y email

- **Informe** (`WeeklyReport`, consulta pura sobre los read models): copias hechas y fallidas, tareas sin copia correcta en más de su periodo, espacio por destino y su crecimiento, alertas abiertas, verificaciones y pruebas de restauración. Se genera cada **lunes a las 09:00** (configurable: diario, semanal o mensual) y se envía por los canales elegidos: notificación del sistema (resumida), **email** y webhook (JSON). También se puede ver y exportar a HTML desde el Registro.
- **Email** (`EmailSender`, SMTP con TLS obligatorio salvo que se desactive explícitamente, `lettre`): servidor, puerto, usuario, remitente y destinatarios; la contraseña al llavero. Además del informe, el email es un **canal más** para las alertas (§10.10), con su preferencia por tipo y el mismo *throttling*. "Enviar email de prueba" en Ajustes.
- El email nunca incluye contraseñas ni contenido de ficheros: solo nombres, cifras y enlaces `arka://` que abren el detalle en la app.

**Detalle de lo implementado**

- **Informe** (`daily::report`, puro): ejecuciones terminadas en `[desde, hasta)` (correctas, con avisos, fallidas, canceladas y lo guardado), fallos por tarea, tareas **atrasadas** (sin copia correcta en más de 1,5 periodos + 1 h, siendo el periodo la separación entre dos disparos; una que nunca lo intentó no está atrasada), el espacio de *Este Mac* y su crecimiento, los servidores con poco espacio (`rm_space`), las alertas abiertas y la verificación. Las pruebas de restauración (§10.11) se añadirán cuando existan. Lee de `DailyReader` (SQL sobre `runs`, `versions`, `rm_alerts`, `rm_space` y `activity`) y `SchematicReader`.
- **Programación**: diaria, semanal (día ISO) o mensual (día 1–28) a una hora local; `ReportScheduler` lo comprueba cada minuto y guarda la fecha **antes** de enviar (un fallo no se repite cada minuto); el primer arranque solo fija la referencia. "Enviar ahora" (`SendReportNow`) no mueve la programación. Canales: notificación (resumen, tipo `report`), email (texto y HTML) y webhook (`event: "report"`).
- **HTML** (`render_html`): página autocontenida, sin *scripts*, clara y oscura, con enlaces `arka://plan/<id>`; también desde Registro → Informe → "Exportar a HTML".
- **Email** (`SmtpEmailSender`): `lettre` no está en el árbol de dependencias, así que es un cliente SMTP mínimo sobre la pila rustls (*ring*) del webhook: `EHLO` → `STARTTLS` (o TLS desde el primer byte) → `AUTH PLAIN`/`LOGIN` → `MAIL FROM` → `RCPT TO` → `DATA` (base64 UTF-8, `multipart/alternative`) → `QUIT`. Con `STARTTLS` un servidor que no lo ofrece se rechaza; sin cifrar solo si el usuario lo elige. El certificado se valida con las raíces de Mozilla; direcciones validadas y asunto sin saltos de línea. La contraseña va al llavero (`SetEmailPassword`, `arka/email/smtp`); `DailySettings` (clave `daily_ops` de `settings`) solo guarda la referencia.
- **Avisos por email**: `NotificationCenter::with_email(EmailAlerts)`, con preferencia por tipo independiente de la notificación del sistema y el **mismo *throttling***.

### 10.15 Pipeline de una copia incremental deduplicada

> RF-66, [ADR-013](adr/0013-copias-incrementales-deduplicadas.md) punto 9. Formato en §12.4.

Mismas fases que §10.2 y mismas garantías: nada visible con su nombre definitivo antes de verificarlo, `Cleanup` siempre, la retención solo tras una ejecución correcta y el éxito solo con el principal confirmado.

| Fase | Qué hace | Progreso |
|---|---|---|
| `Preparing` | Lo de §10.2 y además: abre el repositorio deduplicado del principal (lo **inicializa** si no existe: `repo.json` y, si el destino cifra, `key.age`); toma el candado del destino (`DestinationLocks`, cancelando una compactación en curso) y el del repositorio (`locks/<install-id>.json`; si otra instalación lo tiene vigente, `Permanent(RepositoryInUse)`); obtiene la clave de deduplicación del llavero (si falta: ver §16.1); pone al día la caché del índice con los segmentos nuevos del destino; carga el **árbol anterior** de la tarea (el de su última versión `Available` en el principal, de la caché o descargándolo); y estima los bytes nuevos con el listado (los ficheros que parecen cambiados) para la comprobación de espacio y la ETA | indeterminado |
| `Extracting` ("Leyendo cambios") | Lista el origen (con `.arkaignore` y *globs*, §6.3.2) y, para cada fichero, `ChangeDetector` decide **reutilizar** (copia su fila del árbol anterior: fragmentos, SHA-256 y metadatos, sin abrirlo) o **leer**. Lo que se lee pasa por un canal acotado a un hilo bloqueante que calcula su SHA-256 y lo trocea (FastCDC, §12.4); cada fragmento se identifica con su HMAC | ficheros leídos y reutilizados, bytes leídos |
| `Compressing` ("Empaquetando"), a la vez | Un fragmento que no está en la caché del índice ni en esta ejecución es **nuevo**: se comprime (zstd 3, o tal cual si no ahorra un 3 %) y se añade al paquete abierto del staging. Al llegar a 32 MiB, el paquete se cierra, se **verifica** (se relee su tabla, se descomprime cada fragmento y se comprueba su HMAC) y pasa a la cola de subida | bytes nuevos y reutilizados |
| `Storing`, solapado | Cada paquete verificado se cifra para cada destino que cifra y se sube **en cuanto se cierra** a todos los destinos de la tarea conectados (cola de 4 paquetes por destino: ≤ 128 MiB de staging; una copia lenta frena la ejecución, como hoy en `Storing`). Al terminar la lectura: último paquete, **segmento** del índice, **comprobación de presencia** (`stat` o lista de lo subido) y, solo entonces, `.sha256` y **árbol** de la versión: la confirmación. En cada copia, el árbol se escribe solo si su índice tiene ya todos los fragmentos que nombra; si no (estaba atrasada), recibe los paquetes nuevos y queda `Pending` para el sincronizador | bytes subidos por destino |
| `Verifying` | El **árbol** antes de confirmarlo: cada fragmento que nombra está en el índice o en un paquete de esta ejecución, cada fichero guardado tiene su lista de fragmentos y las sumas de tamaños cuadran. (Los paquetes se verifican uno a uno al cerrarse, antes de subirlos.) | — |
| `Cataloging` | `BackupVersion { format: Dedup, dedup: DedupStats }` con sus copias. Marca como confirmados en la caché los fragmentos de los segmentos escritos | — |
| `Retention` | Igual que hoy (§7.5): borra árboles; si toca, pide una compactación (§10.16) | n/total |
| `Cleanup` | Siempre: borra los paquetes y el árbol del staging, aborta las subidas en curso y borra los paquetes que esta ejecución subió sin llegar a escribir su segmento (lo que no pueda, la compactación tras 24 h); suelta los candados | — |

El orden real es `Preparing → Extracting (+ Compressing y subida de paquetes) → Verifying (árbol) → Storing (segmento y confirmación) → Cataloging → Retention → Cleanup`; el Gantt de fases (§8.2) muestra la subida solapada como parte de `Extracting` y el final de la subida y la confirmación como `Storing`.

**Detección de cambios** (`ChangeDetector`, puro):

- **Reutilizar** exige que la fila anterior exista, esté `stored`, tenga fragmentos de la **misma época** de la clave, ninguno marcado como perdido en la caché, y que coincidan el tamaño y la fecha de modificación a la precisión del origen (nanosegundos en local; segundos en SFTP y en FTP con `MLSD`), y en local además `inode`, dispositivo y `ctime`.
- **Leer siempre**: un fichero cuya fecha cae a menos de **2 s** del inicio del listado (se está escribiendo); FTP sin `MLSD` (fechas de minuto o de día); la primera copia de una época nueva; y la **lectura completa periódica** (`full_read_every`, 30 días por defecto, o `RequestFullRead`), que también renueva los ficheros cuyo contenido cambiara sin cambiar fecha ni tamaño.
- Un fichero leído cuyo SHA-256 es igual al anterior cuenta como "sin cambios de contenido" (sus fragmentos ya existían: no añade nada).
- Los estados de §12.3 (`changed`, `vanished`, `unreadable`, `skipped`) y sus avisos son los mismos que con zip; un fichero ilegible **no** hereda el contenido de la versión anterior.

**Telemetría**: `RunProgress` (§10.4) gana `bytes_read` (del origen), `bytes_new` y `bytes_reused` (sin comprimir), `bytes_uploaded` (por destino, ya comprimido y cifrado), `files_read`, `files_reused` y `chunks_new`. La ETA suma lo que queda por leer (los ficheros a leer y sus tamaños se conocen tras la detección) y lo que queda por subir (lo nuevo comprimido, estimado con la razón de compresión hasta ese momento), cada parte a su velocidad medida o al límite de ancho de banda (§10.17) si es menor.

**Cancelación**: entre ficheros, entre fragmentos y entre subidas de paquetes; sigue el camino `Cancelling → Cleanup → Cancelled` sin árbol y sin paquetes con nombre definitivo sin segmento (o los borra la compactación).

**Errores**: los de §10.3. Además: `Permanent(RepositoryInUse)` (otra instalación escribe), `Permanent(DedupKeyMissing)` ("Desbloquea *X* una vez para continuar las copias incrementales", §16.1), `Permanent(RepositoryFormat)` (versión de formato desconocida) y `Transient` para la falta momentánea de un paquete en la comprobación de presencia (se reintenta la subida).

**Recuperación tras un cierre** (§10.1): una ejecución que murió con el árbol ya confirmado en el principal se **adopta** (el árbol se comprueba contra su `.sha256` y contra el índice); si no llegó a confirmarlo, se cierra como `Interrupted` y sus paquetes sin segmento los borra la compactación.

**Detalle de lo implementado (copias incrementales a un principal sin cifrar)**

- **Puertos** (`application::storage::dedup`): `DedupRepositories` (`begin_write`, `open_version`, `adopt` y `scan`), `DedupWriter` (`previous`, `add_file`, `reuse`, `add_entry`, `finish_packs`, `verify`, `commit`, `stats`) y `DedupCleanup`; `VersionReader` en `ports` (§11.1). Errores de apertura: `DedupOpenError::{InUse, Format, EncryptionChanged, KeyLocked, Key, Cancelled, Store}`, que la ejecución traduce a `RepositoryInUse`, `RepositoryFormat`, `DedupEncryptionChanged`, `DedupKeyMissing` (los dos últimos; permanentes) o, si son de red o disco (`StoreError::Io`/`Unavailable`), a `DedupStorage` **transitorio** (se reintenta con *backoff*).
- **Adaptador** (`infrastructure::dedup`): `DedupService` sobre los `RepositoryObjects` de cada familia, el candado `ObjectLocks` del repositorio, los `DestinationLocks` (ahora creados en `StorageParts` y compartidos por el sincronizador, las transferencias y las ejecuciones incrementales) y una caché de índice por destino en `<carpeta de caché>/dedup/<destino>/index.sqlite` (una sola conexión por repositorio en el proceso). `KeychainDedupKeys` guarda la clave en el llavero (`arka/dedup/key`, en hexadecimal) y la crea con la primera copia incremental. El id de la instalación (`install-id`) se guarda junto a `arka.db`.
- **`Preparing`**: el listado de siempre; después el principal (estado, espacio, cuota). Un principal que cifra se escribe cifrado (§16.4, issue #34). `begin_write` espera el destino (`DestinationLocks`), toma el candado del repositorio (otra instalación con uno vigente → `RepositoryInUse` con el nombre de su equipo), inicializa el repositorio la primera vez (`RECOVERY.md` y `repo.json`, por este orden), borra los restos de escrituras cortadas (`remove_orphans`), pone al día la caché con los segmentos nuevos y **olvida** un segmento conocido que el listado no muestra solo si, al preguntar por él por su nombre, tampoco está (un listado parcial no puede tirar segmentos reales, y uno que borró la compactación de otro Arka no puede seguir contando: sus paquetes ya no existen) y carga el **árbol anterior**: el de la última versión incremental `Available` en el principal (en su sitio en un volumen, descargado si no), con cada fila marcada como *perdida* si algún fragmento suyo no se puede leer. Un candado renovado cada 5 min mientras dura la escritura. La detección de cambios (`ChangeDetector`) decide cada fichero; la comprobación de espacio usa los bytes de los ficheros a leer.
- **`Extracting` + `Compressing`**: un fichero reutilizado copia su fila (fragmentos y SHA-256) con los metadatos del listado, sin abrirlo; uno leído pasa por un canal acotado (8 × 1 MiB) a un hilo bloqueante que calcula su SHA-256, lo trocea y empaqueta los fragmentos nuevos en el paquete abierto del *staging*. Un paquete lleno se cierra, se **verifica** (tabla, zstd y HMAC de cada fragmento) y va a una cola de 4 hacia una tarea de subida que lo escribe con la escritura atómica del destino, comprueba su tamaño y lo registra en la caché *sin confirmar*. Ficheros desaparecidos o ilegibles: los avisos de siempre y su fila sin contenido. `finish_packs` cierra el último paquete y espera las subidas.
- **`Verifying`**: todo fragmento que nombra el árbol está confirmado en la caché o en un paquete de esta escritura, y la suma de tamaños cuadra con lo leído y reutilizado.
- **`Storing`**: **comprobación de presencia** (`stat` de cada paquete hasta 64; una lista de `packs/` si son más) **antes** de nombrar nada → segmento (solo si hay paquetes nuevos) → la caché lo confirma → `.sha256` → **árbol** (el índice de §12.3 escrito con el mismo escritor que el de los zip, en formato 3, y sellado con zstd por `arka-dedup::tree::seal_file`). Así un segmento o una caché nunca confirman un paquete que el destino no tiene. Después se cuentan sus referencias en la caché y se sueltan los candados. Desde el inicio de `Storing` la escritura ya no se abandona.
- **Copias en la misma ejecución** (issue #35): tras confirmar el principal, todavía en `Storing`, cada destino de copia de la tarea que esté conectado recibe la versión con `DedupRepositories::replicate` (detalle en «Copias entre destinos», abajo): solo los fragmentos que **su** repositorio no tiene, leídos del principal, su segmento y el árbol. Espera como mucho 30 s el destino si otro escritor lo tiene (el sincronizador, una compactación, que cede); un destino desconectado, deshabilitado u ocupado, o un error transitorio, deja la copia `Pending`; uno permanente (credenciales, la cuota `StopAndWarn`, un repositorio con otro cifrado), `Failed`. Nunca cambia el resultado de la ejecución.
- **`Cataloging`**: `BackupVersion` con `format = Dedup`, sus `DedupStats` (`new_stored_bytes` = paquetes + segmento + árbol) y la copia del principal con el tamaño nuevo y el SHA-256 del árbol; cada copia, con lo que **añadió** a su destino (paquetes, segmento y árbol enviados) y el SHA-256 de su árbol tal como quedó allí (sellada con su clave si cifra), o `Pending`/`Failed`. La retención borra el árbol y su `.sha256` (los paquetes, hasta la compactación, §10.16).
- **`Cleanup`**: además de lo de siempre, `DedupCleanup` para la tarea de subida, borra los paquetes **que esta escritura creó** sin segmento (un paquete ya presente, de caché incompleta o de otra escritura, no se toca) y suelta los candados; vale también cuando el intento se abandona (cancelación o tiempo máximo).
- **Restaurar** (§10.7), **prueba de restauración** (§10.11) e **informe/búsqueda/comparación** (§12.3): `FormatVersionReader` abre la versión desde el primer destino conectado con una copia `Available` (el principal primero); `Fetching` no descarga nada; `Verifying` comprueba el árbol contra el registro y que todos sus fragmentos están indexados y sus paquetes presentes. Cada fichero se lee fragmento a fragmento (un rango de su paquete; en su sitio en un volumen), cada fragmento se descomprime y, si esta instalación tiene la clave de su época, se comprueba su HMAC; al final, el SHA-256 del fichero tiene que ser el del árbol o la lectura falla (y la escritura atómica de la restauración descarta el fichero). El árbol se procesa en **streaming** al abrirlo (solo se guardan las entradas y sus fragmentos, no una segunda copia de sus filas) y el lector comparte el `CancellationToken` de la operación: cancelar una restauración o una exportación detiene la descarga en curso en el siguiente fragmento, y el árbol se descarga al disco (nunca a memoria). El lector de índices abre el árbol (descomprimido una vez en su carpeta temporal) como un índice de formato 3.
- **`RebuildCatalog`**: `DestinationsScanner` busca además, en la carpeta de cada tarea de cada destino conectado (*Este Mac* incluido), los `*.tree.zst`; cada uno se describe con su árbol (y su `.sha256`, o calculado) con sus `DedupStats`.
- **Adopción** (§10.1): `ZipVersionAdopter::with_dedup` busca en la carpeta de la tarea del principal un árbol de esa ejecución que el registro no conozca; lo adopta si coincide con su `.sha256` y todos sus fragmentos están indexados; si no puede confirmarlo (falta el `.sha256`, la caché local no conoce algún fragmento) lo deja en el destino y lo anota como *no confirmado*: nunca lo borra, porque un árbol presente es una versión y sus paquetes dejarían de ser basura.
- **Tareas**: `OptionsInput` acepta `format` (`zip` | `dedup`, *zip* por defecto) y `fullReadEveryDays`; `UpdatePlan` sin `format` conserva el modo que tenía la tarea. Todavía no hay UI para elegirlo.
- **`FileStat`** gana `inode` y `device` (orígenes locales en Unix) para la detección de cambios.
- **Desviaciones**:
  - Las fechas de los listados son segundos enteros (también en local), así que la detección compara a la precisión de segundos; FTP se lee siempre (no se sabe si el listado vino de `MLSD`).
  - El último árbol de cada tarea se guarda en la caché local desde el cifrado (§16.4); si no está, se lee del principal (en su sitio en un volumen).
  - Restaurar no usa una caché de paquetes en el *staging*: lee por rangos solo los fragmentos de lo seleccionado.
  - La lectura completa periódica cuenta desde la última versión sin árbol anterior (`parent` vacío).
  - La exportación XML de la configuración (§9.5) todavía no lleva el modo de copia.
- **Pruebas**: `crates/infrastructure/tests/dedup_repository.rs` (escritura, reutilización, cambio en medio de un fichero grande con 1–2 fragmentos nuevos, lectura comprobada; un fallo inyectado en cada paso de la confirmación —paquete, segmento, presencia, `.sha256` y árbol— nunca deja un árbol sin sus paquetes; una escritura cancelada no deja nada; otra instalación no puede escribir; adopción y escaneo; y, con `--ignored`, lo mismo sobre SFTP y MinIO), `application::execution::dedup_pipeline_tests` (fases, reutilización, copias pendientes, errores y una cancelación en cada fase), la adopción en `infrastructure::execution::adopt` y el e2e `app/tests/dedup_e2e.rs` (primera copia, segunda sin cambios sin leer nada, un cambio en medio, restaurar todo y una selección con los mismos SHA-256, y otro Arka que encuentra las versiones con `RebuildCatalog`).

**Detalle de lo implementado (copias entre destinos y «Exportar como zip», issue #35)**

- **Puerto**: `DedupRepositories::replicate(from, to, ReplicateRequest { plan, tree, sha256, lock }, ctx) → ReplicatedCopy { file, stored_size, stored_sha256, key, chunks_sent, chunks_present, pack_bytes_sent, already_there }` y `ReplicateError::{Source, Target, Busy, Cancelled}` (`is_transient` decide pendiente o fallida). `TargetLock::Held` (el sincronizador y las transferencias ya tienen el destino en `DestinationLocks`) o `Wait(30 s)` (una ejecución: cancela una compactación del destino, que cede, y si sigue ocupado la copia queda pendiente). Adaptador: `infrastructure::dedup::replicate`.
- **Una copia, en orden seguro**: se lee el árbol del origen y se comprueba contra el SHA-256 del registro (si el origen cifra, hace falta desbloquearlo: si no, `Source(Locked)` y la copia **espera**); se toma el candado del repositorio del destino (`locks/<install-id>.json`), se abre (o se **inicializa**) su repositorio, que tiene que cifrar si y solo si cifra el destino, y su `key.age` recibe la clave de esta instalación; se borran los restos de escrituras cortadas. Los fragmentos que **faltan** se calculan comparando ids con la caché del índice del destino (la clave de deduplicación es la misma en todos los destinos); se leen del origen por paquete —entero si es un volumen en claro o hace falta al menos la mitad; si no, solo los rangos de sus *blobs* (en un origen cifrado, solo sus bloques de 64 KiB)—, se comprueban (zstd y el HMAC con la clave de su época) y se copian **sin recomprimir** a paquetes nuevos del destino (uno por época), que se verifican, se cifran para él si cifra y se suben. Después la **comprobación de presencia** (`stat` de cada paquete), el **segmento** (la caché los confirma), el `.sha256` y el **árbol** —tal cual si ninguno de los dos cifra; si no, cifrado para el destino—, que se **vuelve a leer** y se compara antes de contar sus referencias en la caché. Reemplazar un árbol dañado es atómico (`put_bytes` sustituye el objeto: el anterior sigue nombrado hasta que el nuevo está completo).
- **Cortes y reanudación**: un fallo antes del segmento borra los paquetes que **esa** copia subió (nada los nombra), nunca uno que ya estuviera en el destino; después del segmento quedan indexados y la siguiente copia ya no los envía. Ningún corte deja un árbol sin sus fragmentos. Repetir una copia terminada no escribe nada (`already_there`: el árbol está y su `.sha256` cuadra).
- **Sincronizador** (§10.6): ya encola las versiones incrementales. Origen: la copia del **principal** si está disponible y conectada; si no se puede leer (bloqueado, ausente o le faltan fragmentos), cualquier otro destino con la versión `Available`. Sin origen utilizable, la copia sigue pendiente.
- **Transferencias** (§6.11.2): `copy_one_dedup` copia cada versión incremental del alcance con `replicate` (los dos destinos ya retenidos); la copia se registra con `copy_transferred` (mismo SHA-256: los dos en claro) o `copy_resealed` (otra clave). Un origen cifrado y bloqueado pausa la transferencia («Desbloquea…»); `sealed_in_scope` exige el origen desbloqueado para cualquier copia incremental cifrada (se lee fragmento a fragmento) y sigue pidiendo `allowDecrypt` si el destino nuevo no cifra. El límite FAT32 no aplica. Al mover, liberar la copia del origen borra su **árbol** a través del repositorio (`delete_copy_file`) y solo si la del destino nuevo está verificada (`release_transferred`); al acabar se pide una compactación del origen (`CompactionReason::Manual`).
- **«Exportar como zip»** (`ExportVersionAsZip(versionId, folder)` → `ExportedZipDto { path, sizeBytes, sha256, files }`, contexto *Storage*, no transaccional): la versión se lee del primer destino conectado que la tiene (el principal primero; uno bloqueado responde `destination_locked` si ninguno más puede) y se escribe como un **zip de Arka** (§12.2): `files/…` (cada fichero comprobado contra su SHA-256 mientras se lee), `manifest.json` (con `"exported_from": "dedup"`) y `.arka/index.sqlite` (el árbol convertido en un índice de formato 2: `zip_entry` de cada fichero, sin las columnas ni la tabla de la deduplicación). Se escribe en un temporal oculto de la carpeta, se **verifica** (CRC de cada entrada), se escribe su `.sha256` y se renombra; nunca pisa un fichero (`web-01_files-www_2026-11-26_031500 (2).zip`). En la UI, «Exportar como zip…» en el menú de una versión incremental del Registro, con el diálogo de carpeta del sistema y un aviso al terminar.
- **Desviaciones**: las copias de una ejecución se entregan **después** de confirmar el principal y leyendo de él (no subiendo los paquetes a la vez a todos los destinos); por eso un destino de copia atrasado recibe en la misma ejecución todo lo que le falta y queda `Available` (no `Pending`), y con un principal cifrado y bloqueado las copias esperan al sincronizador. `key.age` del destino solo recibe la clave actual de esta instalación (no las épocas antiguas de los fragmentos copiados). «Exportar como zip» no tiene progreso ni cancelación (la llamada espera a que termine). La carpeta se elige con el diálogo que ya existía (`pick_download_folder`, no un `pick_export_folder` aparte), y como `VersionDto` aún no lleva `format`, la UI reconoce una versión incremental por su fichero (`….tree.zst`).
- **Pruebas**: `crates/infrastructure/tests/dedup_replicate.rs` (un pendrive que se pone al día recibe solo 1–4 fragmentos de un fichero grande cambiado en medio, con los bytes de los paquetes contados; copias a y desde un destino cifrado —leer de él exige desbloquearlo— sin nombres en claro; cortes en un paquete y en el árbol que nunca dejan un árbol sin sus fragmentos y una reanudación que no envía ningún fragmento; un zip exportado que abren `zip` y `unzip -t` con el SHA-256 de cada fichero, su manifiesto y un índice de formato 2; y, con `--ignored`, una copia de un volumen a MinIO cortada en un paquete y en el árbol y reanudada), `application::execution::dedup_pipeline_tests` (copias en la ejecución, destino ausente u ocupado → pendiente, rechazado → fallida), `application::storage::transfer_tests::dedup` (el sincronizador entrega desde el principal; mover nunca libera una versión no verificada y pide la compactación del origen) y el e2e `app/tests/dedup_sync_e2e.rs` (copia en la ejecución a un pendrive, desenchufado y vuelto a enchufar con menos de 4 MiB enviados, transferencia que lo mueve a otro disco y exportación abierta con `unzip`).

**Detalle de lo implementado (verificación, reparación y recuperación, issue #36)**

- **Comprobación de paquetes** (`DedupRepositories::check_packs(destination, PackSample, ctx) → PackCheck`, adaptador `infrastructure::dedup::check`): una lista de la raíz del destino contra la caché del índice —todo paquete indexado tiene que estar y medir lo que dice el índice (un paquete truncado o borrado se detecta sin leerlo)— y una **muestra rotatoria** leída de vuelta: el SHA-256 del paquete tal como está guardado frente a su nombre (sin contraseña, también en destinos cifrados) y, si el repositorio está en claro o el destino desbloqueado, además su cabecera (`repo_id`), su tabla frente al índice y cada fragmento (zstd y HMAC con la clave de su época). `PackSample { share_percent: 5, min_bytes: 2 GiB }`: cada pasada lee al menos el 5 % de los paquetes y, mientras queden, al menos 2 GiB (lo que sea mayor), así que en 20 pasadas como mucho se han leído todos. La rotación sigue el orden de los ids de los paquetes y recuerda el último leído en los metadatos de la caché local (`pack_check_cursor`, con `last_pack_check_at`), no en una tabla `dedup_repositories`. Cada paquete se lee con el destino retenido (`DestinationLocks`, uno a uno: una copia no espera a toda la pasada). Un error de red o del destino detiene la comprobación sin marcar nada; solo un paquete ausente, truncado, con otro SHA-256, que no se descifra, con otra tabla o con un fragmento que no cuadra cuenta como dañado. Antes de marcarlo se vuelve a leer el índice del destino (una compactación pudo consolidarlo entretanto).
- **Daños**: el paquete se marca *perdido* en la caché (`mark_pack_missing`): sus fragmentos dejan de estar disponibles para leer y para deduplicar. Los paquetes ya marcados que vuelven con su tamaño se releen en cada pasada y, si están bien (comprobación completa), se desmarcan. La caché gana `lost_chunks`, `damaged_trees` y `tree_lost`: un fragmento está **perdido** si ningún paquete confirmado y presente lo tiene; si la caché tiene todos los segmentos del destino también cuenta uno que no conoce, y si no (segmentos cifrados que se quedaron fuera con el destino bloqueado) solo los de paquetes conocidos y dañados. Antes de nombrar los árboles dañados se cuentan los árboles presentes que la caché no conocía (`reconcile_trees`).
- **`CheckRepositories { destinationId? }`** (comando interno, sin IPC, no transaccional): por cada destino conectado con repositorio, `check_packs`; los paquetes nuevos dañados quedan en el destino (`DedupRepositoryDamaged`, actividad) y las copias cuyos árboles nombran fragmentos perdidos pasan a `Corrupt` (`mark_copy_corrupt`); las demás no se tocan. Devuelve `RepositoriesCheckDto` (repositorios, paquetes leídos, dañados, fragmentos perdidos y copias corruptas). La **verificación periódica** (`VerificationService`) lo lanza una vez al principio de cada pasada, antes de las versiones, y su resumen en la actividad añade "N paquetes de copias incrementales leídos, M dañados".
- **`VerifyVersion`** de una copia incremental (`DedupRepositories::verify_tree(destination, file, expected) → TreeHealth`): en cualquier destino conectado (también remoto: el árbol se descarga, es pequeño) comprueba el árbol tal como está guardado frente al SHA-256 de la copia y que todo fragmento que nombra se puede leer (`Intact`, `Missing`, `Corrupt` o `Damaged { lost_chunks }`, que cuenta como `Corrupt`). Un árbol que la caché no había contado se cuenta en ese momento si se puede leer (bloqueado: vale su SHA-256).
- **Una copia que cambia de estado sin que cambie el de la versión** (otra copia la sigue dejando `Available`) emite igualmente `VersionCorruptDetected` / `VersionMissingDetected`, y `VersionVerified` cuando vuelve a estar bien y no queda ninguna copia dañada: así el registro muestra el estado de cada copia (lo proyecta `StorageProjector`) y la alerta "Versión dañada" se abre y se resuelve. Antes, el estado de una copia que no cambiaba el de la versión no llegaba a `rm_versions`.
- **Autorreparación**: la siguiente copia de la tarea no reutiliza las filas del árbol anterior con fragmentos perdidos (`ChangeDetector`) y escribe de nuevo los fragmentos que no están en un paquete vivo. Como los paquetes se nombran por su contenido, el paquete reescrito puede ser **el mismo** que estaba dañado (mismos fragmentos en el mismo orden): la escritura atómica sustituye el fichero y la caché lo vuelve a dar por presente (`insert_pack` limpia la marca). Las copias corruptas de versiones anteriores vuelven a `Available` en su siguiente verificación.
- **"Reparar"** (`RepairRepository(destinationId)` → `RepairOutcomeDto { lostChunks, repairedChunks, stillLost, bytesWritten, sources, lockedSources, restoredCopies }`, IPC `repair_repository`, botón **Reparar** en el panel del destino con `useRepairRepository`): con el destino (y los de origen) retenidos y el candado del repositorio, calcula los fragmentos perdidos y los copia, sin recomprimir, desde los demás destinos conectados que los tienen (la misma clave de deduplicación: los mismos ids), con el camino de las copias entre destinos (`copy_chunks`: comprobados con zstd y HMAC, cifrados para el destino si cifra) y en el orden seguro (paquetes → segmento → comprobación de presencia, `commit_packs`). Un origen cifrado y bloqueado se salta y se nombra (`lockedSources`: "Desbloquea *X* para reparar con sus copias"). Después vuelve a verificar las copias corruptas de ese destino (`VerifyVersion`) y cuenta las que vuelven a estar disponibles. Los paquetes dañados se quedan hasta que la compactación los borra (ya no están indexados como presentes).
- **Prueba de restauración** (§10.11) de una versión incremental: la muestra se tomaba del índice con su `zip_entry`, que un árbol no tiene, así que la prueba pasaba **sin comprobar nada**; ahora la entrada de cada fichero es `files/<ruta>` (la que sirve `DedupEntries`) y la muestra se lee de los fragmentos y se compara con el SHA-256 del árbol.
- **Recuperar Arka** (§16.2) desde un destino con repositorio deduplicado, también cifrado: `OpenRecoverySource` desbloquea y lleva la clave de `key.age` al llavero (`adopt_key`; las épocas anteriores se siguen leyendo de `key.age` cuando hace falta comprobar HMAC); al abrir el repositorio la caché del índice se reconstruye desde los segmentos (descifrados); `RebuildCatalog` (el escaneo de cada destino) además cuenta las referencias de todos los árboles presentes, y la siguiente copia lee el árbol anterior del destino y no lee ni sube nada que ya esté.
- **Desviaciones**: la comprobación completa a mano (`CheckDedupRepository(readData)`) y la reconstrucción del índice desde las tablas de los paquetes quedan para más adelante (la UI no tiene "Comprobar todo"); no hay una alerta propia "Repositorio incremental dañado": avisan la actividad y la alerta de las versiones dañadas; la rotación es por id de paquete y no "los verificados hace más tiempo primero" (es equivalente: cada pasada sigue donde se quedó la anterior).
- **Pruebas**: `crates/dedup/tests/cache.rs` (fragmentos perdidos y árboles dañados, con y sin todos los segmentos); `crates/infrastructure/tests/dedup_check.rs` (la rotación lee un paquete por pasada al 25 % y un byte cambiado en cada paquete aparece una vez por pasada, todos en cuatro; un paquete truncado daña solo el árbol que lo usa y la siguiente escritura lo repara; "Reparar" desde un pendrive tras borrar los paquetes de *Este Mac*; un destino cifrado y bloqueado se comprueba por el SHA-256 y se repara cifrado); el dominio (`a_damaged_copy_is_said_even_when_another_one_keeps_the_version_available`); la pasada de verificación (`a_pass_waits_for_the_runs_and_summarises`); y el e2e `app/tests/dedup_verify_e2e.rs` (un paquete truncado deja corrupta solo la copia de *Este Mac* de la versión que lo usa; "Reparar" desde el pendrive; truncado otra vez, la siguiente copia lo repara sola; la prueba de restauración lee su muestra de los fragmentos; y otro Arka con el llavero y la caché vacíos recupera un *Este Mac* cifrado y su siguiente copia no lee ni sube nada). No se han escrito pruebas `--ignored` de SFTP/MinIO para esto.

### 10.16 Compactación de los repositorios deduplicados

> ADR-013 punto 5. Libera el espacio de las versiones borradas.

- **Qué es**: un trabajo de segundo plano por destino (`PruneJob`), dirigido por el mismo *runtime* que el sincronizador (§10.6), con el candado del destino y el del repositorio (`kind: prune`), cancelable, con progreso (`destination://progress` con `phase: "prune"`) y un resumen en la actividad (categoría `system`: "Compactado *Backup SSD*: liberados 12,4 GB · 38 paquetes borrados · 6 rehechos"). Es idempotente: cortado o cancelado, la siguiente lo continúa.
- **Cede el sitio**: si una ejecución, una entrega o una transferencia necesita el destino, la compactación termina el paso en curso, suelta los candados y se reprograma.
- **Vivo**: todo fragmento nombrado por **cualquier árbol presente** en el destino (la lista de `*.tree.zst[.age]`, no solo los del registro). Antes de empezar se lista el destino; un árbol que la caché no conoce se descarga para leer sus fragmentos (si el destino cifra y está bloqueado, la compactación se limita a lo que no depende de él y avisa).
- **Plan** (`PrunePlanner`, puro): con los árboles vivos y el índice, cada paquete es **muerto** (nada vivo: se borra sin leerlo), **a rehacer** (vivo < 50 % —80 % en volúmenes— o de menos de 8 MiB) o se queda. En remotos, como mucho **2 GiB** reescritos por compactación (configurable en el destino; 0 = solo borrar).
- **Orden seguro**: (1) copiar los fragmentos vivos de los paquetes a rehacer a paquetes nuevos (leyéndolos: en un destino cifrado, solo desbloqueado); (2) segmento de esos paquetes; (3) **segmento consolidado** con todo lo vivo; (4) borrar los segmentos anteriores; (5) borrar los paquetes muertos y los rehechos; (6) borrar los paquetes sin segmento de más de 24 h (restos de escrituras cortadas). En cualquier corte, todo fragmento vivo sigue en algún paquete indexado.
- **Cuándo**: tras `Retention` o una retención del sincronizador, si la basura estimada (con la caché, sin I/O) supera el mayor de 5 % del físico o 256 MiB y la última compactación fue hace más de 24 h (volúmenes) o 7 días (remotos); al momento si lo pide la cuota (§6.11.3); con "Compactar ahora" (`PruneDestination`); y nunca con una transferencia de ese destino en curso.
- **Sin contraseña** (destino cifrado y bloqueado): borra paquetes muertos, escribe el segmento consolidado (se cifra con la clave pública) y no rehace; el panel dice "Desbloquea *R2 offsite* para recuperar 3,2 GB más".
- **Coste**: la vista previa (`PreviewPrune`) dice cuánto se descargará y subirá. Los umbrales y el límite de reescritura se pueden cambiar por destino (por ejemplo, desactivar el rehecho en un proveedor con mínimo de retención, como Wasabi).
- **Eventos**: `DedupRepositoryPruned { destination, packs_deleted, packs_repacked, bytes_freed, bytes_rewritten }`; un paquete que falta o no cuadra durante la compactación emite `DedupRepositoryDamaged` (§10.8) y no se toca.

**Detalle de lo implementado (retención y compactación, issue #33)**

- **Borrar una versión incremental** (fase `Retention`, la retención del sincronizador, la cuota y `DeleteVersion`): `support::delete_copy_file` la manda a `DedupRepositories::delete_tree`, que borra el árbol y después su `.sha256` y **descuenta sus referencias** en la caché con los ids que guardó al contarlo (tabla `tree_chunks` de la caché, versión 2; una caché de la versión 1 se reconstruye desde los segmentos). Las reglas de §7.2/§7.4 no cambian (el `RetentionEvaluator` decide igual). Si el destino no tiene un repositorio que este Arka pueda abrir, se borra por el almacén como un zip. Tras borrar algún árbol se pide una compactación (`CompactionReason::AfterRetention`).
- **Cuándo**: `CompactionRuntime` (infraestructura, una compactación a la vez y una por destino, con la *power assertion*) recibe las peticiones por `CompactionHandle` (el `CompactionTrigger` del `StorageContext`). Tras una retención, solo si `compaction_due` (basura de la caché > máx(5 % del físico, 256 MiB) y la última compactación hace más de 24 h en volúmenes o 7 días en remotos; la fecha se guarda en los metadatos de la caché local, no en una tabla `dedup_repositories`); la cuota (`decision.compact`) y "Compactar ahora" la lanzan siempre. `RepositoryCompactor` (aplicación) comprueba que el destino responde y que no hay una transferencia suya en curso, registra en el destino `DedupRepositoryPruned` (resumen en la actividad) y `DedupRepositoryDamaged`, y vuelve a medir la cuota y el espacio.
- **Vivo**: se lista **toda la raíz del destino** (`ObjectPrefix::root()`) y cada `*.tree.zst` que la caché no había contado se descarga y se cuenta (también los de otro Arka o pendientes de `RebuildCatalog`); los contados que ya no están se descuentan. Un árbol ilegible o cifrado, o un segmento que la caché no pudo leer, **detienen** la compactación sin borrar nada.
- **Orden**: (1) los fragmentos vivos de los paquetes a rehacer se leen de su paquete (en su sitio en un volumen; descargado si no), se comprueban (zstd y HMAC si la clave de su época está aquí) y se copian sin recomprimir a paquetes nuevos (uno por época), que se verifican, se suben y quedan *sin confirmar*; (2) un **segmento consolidado** con todos los paquetes que se quedan y los nuevos (no se escribe el segmento intermedio de solo los nuevos: hasta el consolidado los nuevos son restos que la siguiente pasada borra, y los antiguos siguen indexados); (3) se comprueba que todo fragmento vivo legible está en un paquete que se queda; (4) se borran los segmentos anteriores y (5) los paquetes muertos, rehechos y restos. Un paquete rehecho que sale idéntico (mismo id) se queda. Cancelar entre fragmentos borra los paquetes nuevos; cancelar tras el consolidado deja el resto para la siguiente pasada.
- **Ceder el destino**: una escritura incremental que necesita el destino cancela la compactación en curso (`begin_write`), que termina como `interrupted` y el *runtime* la vuelve a pedir a los 10 min.
- **Nunca bajo una lectura** (issue #44): una versión incremental abierta fija al abrirse el paquete y la posición de cada fragmento, y los lee después (restauración, «Exportar como zip», explorador de datos, prueba de restauración, copia entre destinos desde su origen). Cada lectura se registra (`ReaderGates`, por destino) **antes** de abrir el repositorio y lo suelta con una guardia RAII cuando se sueltan la versión y todos los lectores de ficheros que dio. La compactación, ya con el destino tomado, no empieza si hay lecturas: termina como `interrupted` y la siguiente pasada continúa. Una lectura que llega con una compactación en marcha la cancela (como una escritura) y espera a que pare.
- **Planificador**: un paquete pequeño (< 8 MiB) **lleno** solo se rehace junto con otro (solo saldría igual): así una segunda pasada seguida no hace nada. Volúmenes 80 %, remotos 50 % y **2 GiB** reescritos como mucho en remotos (`PruneSettings::defaults`); los umbrales por destino aún no se pueden cambiar.
- **Espacio compartido** (§6.11.3): `DedupRepositories::space` construye el `RepositorySpace` desde la caché (tras reconciliar los árboles; se guarda en memoria y una escritura, borrado, transferencia o compactación lo invalida): cada fragmento una vez con su parte de la cabecera y la tabla de su paquete, las copias repetidas como basura, los árboles presentes (los que el registro no conoce cuentan y nunca se liberan) y los segmentos. `enforce_quota`, `quota_fit`, `observe_quota`, `PreviewDestinationQuota` y la medida del espacio (`SpaceMeasurer`) usan las variantes `*_shared` cuando el destino tiene copias incrementales; borrar un árbol por la cuota no resta su espacio hasta que la compactación lo borra de verdad.
- **IPC y UI**: `compact_repository(destinationId)` y el botón **Compactar ahora** en el panel del destino (`useCompactRepository`); el resumen llega a la actividad.
- **No implementado todavía**: el progreso en `destination://progress` con `phase: "prune"`, `PreviewPrune`, `CancelPrune` y los umbrales por destino. La compactación de repositorios cifrados está en §16.4 (issue #34).
- **Pruebas**: `crates/infrastructure/tests/dedup_compaction.rs` (borrar y compactar libera espacio y lo demás se lee igual; segunda pasada sin cambios; el tope de reescritura aplaza; una pasada cancelada a mitad es segura y la siguiente termina; un árbol que la caché no contó protege sus fragmentos; propiedad con `proptest`: con cualquier secuencia de copias, borrados y compactaciones cortadas en cualquier escritura o borrado, todo fichero de un árbol presente se lee igual), la caché en `crates/dedup/tests/cache.rs`, el planificador en el dominio y el e2e `app/tests/dedup_e2e.rs` (la retención borra el árbol de la primera versión, "Compactar ahora" libera sus fragmentos y la versión que queda se restaura con los mismos SHA-256). Con `--ignored`, `dedup_repository.rs` repite el borrado de árboles y dos compactaciones sobre SFTP (`atmoz/sftp`) y MinIO (el listado de toda la raíz en remoto).

### 10.17 Límite de ancho de banda

> RF-67, ADR-013 punto 10.

- **Política** (`BandwidthPolicy`, VO puro del dominio compartido): `upload` y `download` (`Option<RateLimit>`, 64 KB/s como mínimo) y `windows: Vec<BandwidthWindow { days: DaySet, from: LocalTime, to: LocalTime, upload?, download? }>` (como mucho 16; `to < from` cruza la medianoche). `limits_at(hora local) → (subida?, bajada?)`: la primera franja que contiene la hora y, fuera de todas, los límites base. Ejemplo: base sin límite y "lun–vie 9:00–18:00 · 2 MB/s de subida".
- **Ámbitos**, que se aplican todos a la vez (manda el más restrictivo):

| Ámbito | Dónde se configura | Qué limita |
|---|---|---|
| General | Ajustes → *Red* (`settings.bandwidth`) | todo el tráfico de red de Arka: destinos remotos, NAS montados y servidores que no son *Este Mac* |
| Destino | editor del destino (`Destination.bandwidth`) | escrituras (subida) y lecturas (bajada) de ese destino: entregas, sincronizador, transferencias, restauraciones, compactación, verificación y explorador de datos |
| Servidor | editor del servidor (`Server.bandwidth`, con `apply_to_databases`) | extracción (bajada) y restauraciones y subidas del explorador (subida). Los volcados de BD solo si se marca "Aplicar también a las bases de datos", porque limitar un volcado alarga su transacción consistente |

  Por defecto no hay ningún límite. *Este Mac* y los discos locales no se limitan nunca.
- **Cubo de fichas**: uno por (ámbito, sentido), con capacidad de 1 s de su límite (256 KiB como mínimo) y recarga continua. El puerto `BandwidthGovernor` (§11.1) da a cada operación un `Throttle` con los cubos de sus ámbitos; `Throttle::acquire(bytes)` espera hasta tener fichas en **todos**. Las operaciones piden en trozos de 64 KiB. Una tarea de fondo revisa las franjas cada minuto (y al cambiar la hora del sistema) y cambia los límites en caliente.
- **Dónde se engancha**: `TransferContext` gana `throttle: Option<Arc<dyn Throttle>>`; lo usan los adaptadores de `DestinationStore` y `RepositoryObjects` (escribir y leer), `FileSource::open`, `FileWriter::write_atomic`, `RemoteFs` y, si procede, el escritor de salida de `DatabaseDumper`. La aplicación decide los ámbitos de cada operación; los motores (`engines`) no saben nada de límites (reciben un lector o escritor ya envuelto).
- **Progreso**: las muestras (`run://progress`, `destination://progress`, `transfer://progress`, `files://transfers`) llevan `limitBps` cuando un límite está frenando; la ETA usa el menor entre la velocidad medida y el límite. Las medidas de velocidad de los destinos no cuentan lo limitado (§6.11.1).
- **Eventos**: `DestinationBandwidthChanged` (*Storage*) y `ServerBandwidthChanged` (*Inventory*), en la auditoría de configuración; el general queda en la actividad como cambio de ajustes.
- **Pruebas**: el cubo con un reloj simulado (ráfaga inicial, media sostenida, cambio de límite en caliente, varios cubos a la vez); `limits_at` en los bordes de las franjas, cruzando medianoche y con el cambio de hora; e2e: una subida a MinIO limitada a 1 MB/s tarda lo esperado ±10 %, y una copia con el límite de su servidor no frena las de otro servidor.

**Detalle de lo implementado (issue #37)**

- **Puerto** (`application::ports::bandwidth`): `BandwidthScope` (`General`, `Destination(id)`, `Server(id)` y `ServerDatabase(id)`), `BandwidthDirection` (`Upload` | `Download`), `Throttle` (`acquire(bytes) → bool`, que dice si tuvo que esperar, y `limit_bps()`) y `BandwidthGovernor` (`throttle(scopes, dirección)`, `set_general`, `set_destination`, `set_server` y `limit_now`). `TransferContext` gana `throttle` (`with_throttle` encadena dos si ya tenía uno), `pace(bytes)` (lo llaman los adaptadores por cada trozo) y una **traza** compartida por todos sus clones (`BandwidthTrace`: si algún trozo esperó y el límite vigente), que el que crea el contexto lee después (`with_trace`, `trace()`); `with_progress` crea un contexto hijo que conserva cancelación, límite y traza.
- **Cubo de fichas** (`infrastructure::bandwidth::TokenBucket`, ~100 líneas): capacidad de 1 s del límite (256 KiB como mínimo), empieza lleno y se recarga en continuo; una reserva toma las fichas de golpe y puede dejar el cubo **en deuda** (se espera a saldarla), así que un trozo mayor que la capacidad vale y la media se mantiene. Quitar el límite perdona la deuda; un límite que aparece empieza con el cubo lleno; uno menor recorta las fichas guardadas. El reloj es el puerto `MonotonicClock` (`TokioMonotonic` en la app; uno simulado en las pruebas).
- **Gobernador** (`TokenBucketGovernor`): un cubo por (ámbito, sentido); un `Throttle` guarda sus ámbitos y **busca sus cubos en cada trozo**, así que un límite nuevo, cambiado o quitado se aplica también a las transferencias en curso. Las franjas se recalculan cuando cambia el **minuto del reloj de pared** (puerto `Clock` + la hora local de este equipo, `system_local_time`), no con una tarea cada minuto: un cambio de hora del sistema o de zona horaria se nota en el trozo siguiente (desviación respecto a "una tarea de fondo revisa las franjas cada minuto"). Una espera se duerme en rodajas de 200 ms como mucho para notar un cambio de límite. Varias transferencias con el mismo ámbito comparten su cubo (el general es la suma de todo el tráfico).
- **Ámbitos de cada operación**: los decide la **infraestructura**, no la aplicación (desviación: la aplicación no ve los adaptadores; cada decorador sabe a quién pertenece su tráfico):
  - **Destinos**: `TrackedStore` y `TrackedObjects` (los decoradores que ya contaban las escrituras para "Expulsar") reciben un `DestinationLimiter` con `[General, Destination(id)]` solo si el destino es de **red** (`Remote` SFTP/FTP, S3 y WebDAV; `bandwidth::destination_is_limitable`). `store` y `put` ponen el límite de subida en el contexto; `open`, `get` y `get_range` envuelven el lector en el de bajada. Eso cubre las entregas de `Storing`, el sincronizador, las transferencias entre destinos, la replicación de incrementales, las restauraciones, la verificación, el explorador de datos y la compactación. *Este Mac* y **todos los volúmenes** (también un NAS montado) no se limitan (desviación: el SDD incluía los NAS montados; su escritura es una copia en un hilo bloqueante).
  - Los adaptadores que suben esperan por cada trozo: SFTP y FTP envuelven el fichero del staging en un `ThrottledRead` (64 KiB por lectura); S3 y WebDAV reciben del motor un **gancho neutro** (`arka_engines::pace::Pace`, los motores no saben de límites): S3 parte cada cuerpo (el `PutObject` y cada parte del *multipart*, que comparten el cubo) en trozos de 64 KiB con `Content-Length` explícito, y WebDAV espera entre trozos del fichero.
  - **Servidores**: decoradores de los conectores (`ThrottledFileSource`, `ThrottledFileWriter`, `ThrottledRemoteFs`, `ThrottledDumper`, `ThrottledRestorer`) que `limited_registry`, `limited_restore_registry` y `limited_remote_fs` ponen alrededor de cada conector. Ficheros: `[General, Server(id)]` (extracción y lecturas del explorador de bajada; restauraciones y subidas del explorador de subida). Bases de datos: `ServerDatabase(id)`, que solo usa algún cubo (el del servidor **y el general**) si el servidor marca "Aplicar también a las bases de datos": sin esa marca, ni el límite general frena un volcado (su transacción consistente se alargaría). Los accesos de este equipo (`Local`, Docker local) no se limitan.
- **Velocidad medida** (§6.11.1): `record_speed` recibe si la transferencia esperó por un límite (`ctx.trace().was_throttled()`) y **descarta** la muestra (desviación: el SDD hablaba de marcarla con `throttled: true`; descartarla no toca el evento ni `rm_destination_stats` y tiene el mismo efecto en el nivel, la mediana y la degradación). La medida rápida de "Probar" nunca se limita.
- **Progreso y ETA**: `RunProgressDto`, `DeliveryProgressDto` (`destination://progress`) y `TransferProgressDto` llevan `limitBps` (el límite vigente en el último trozo, leído de la traza del contexto de la entrega); la ETA usa `eta_seconds(resto, velocidad medida, límite)`, el menor de los dos. En una ejecución, `ProgressSink::limit` guarda el límite hasta que cambia la fase. **Pendiente**: `limitBps` de la extracción de una ejecución (el lector de un servidor se limita sin contexto) y de `restore://progress` y `files://transfers`; su velocidad medida ya es la limitada.
- **Comandos y consulta** (contexto `application::bandwidth`): `SetGlobalBandwidth(policy?)` (no transaccional; `settings`, clave `bandwidth`, puerto `BandwidthSettingsStore`; queda en la actividad como `settings.bandwidthChanged`), `SetDestinationBandwidth(destination, policy?)` (rechaza un destino que no es de red) y `SetServerBandwidth(server, policy?, applyToDatabases)` (rechaza *Este Mac*); los tres avisan al gobernador. `GetBandwidth` → el general, cada destino y servidor (`limitable`, su política y `now`, los límites vigentes ahora). Una política sin ningún límite equivale a ninguna. Al arrancar, `load_limits` da al gobernador los límites guardados, y un oyente del bus de eventos (`bandwidth_runtime`) aplica cualquier otro cambio (`ServerBandwidthChanged`, `DestinationBandwidthChanged` de una importación, un servidor o destino quitados).
- **DTO**: velocidades en bytes/s, días como máscara (bit 0 = lunes), horas `HH:MM` locales.
- **Exportar e importar** (§9.5): `<bandwidth upload download apply-to-databases>` con `<window days="mon,…" from to upload download/>` en `<server>` y `<destination>`, opcional (el formato sigue siendo la versión 1: un fichero sin él es válido y un Arka anterior lo ignora; el XSD lo declara). **Pendiente**: el límite general no viaja (vive fuera de `Settings`).
- **UI**: Ajustes → **Red** (`NetworkSection`): el límite general con su resumen ("↑ 1 MB/s · 1 franja · Ahora: sin límite") y la lista de destinos de red y servidores con el suyo; el mismo diálogo (`BandwidthDialog` + `BandwidthEditor`: subida y bajada fuera de las franjas en MB/s, vacío = sin límite, hasta 16 franjas con días, desde, hasta y sus límites, plantilla "Horario de oficina") se abre desde el panel de un destino de red ("Límite de velocidad") y desde el editor del servidor (sección propia, con "Aplicar también a las bases de datos"). La lógica de las franjas (`features/settings/model/bandwidth.ts`) replica la del dominio. **Pendiente**: la vista de la semana en Ajustes → Red, el *tooltip* "limitada a 2 MB/s" de las líneas y el icono `gauge` del dock (los datos ya llegan en `limitBps`).
- **Pruebas**: el cubo (ráfaga, ritmo sostenido, suelo de capacidad, cambio de límite, reloj que retrocede); el gobernador con reloj simulado (sin política no espera, ráfaga y ritmo sostenido, gana el más estricto entre general, destino y servidor, los volcados solo con la marca, un ámbito compartido reparte su cubo, un límite cambiado o quitado en plena transferencia, franjas en los minutos exactos, cruzando medianoche y con el cambio de hora de Madrid del 29/03/2026); los lectores y escritores troceados; las órdenes, la consulta y la carga inicial con *fakes*; el almacén del límite general; la ida y vuelta del XML; y vitest de las franjas y la validación en la UI. Con `--ignored` (Docker): `crates/infrastructure/tests/bandwidth_e2e.rs` sube 12 MB a MinIO con 1 MB/s (dos partes en paralelo que comparten el cubo) en (12 − 1) s ± 10 %, marca la traza como limitada, descarga a 4 MB/s y, sin límite, tarda menos de la mitad.

## 11. Conectores (puertos y adaptadores)

### 11.1 Puertos (`application::ports`)

```rust
#[async_trait]
pub trait DatabaseDumper: Send + Sync {
    fn supports(&self, access: &AccessKind) -> bool;
    async fn inspect(&self, conn: &ResolvedAccess, db: &DbName) -> Result<DbCatalog, ConnectorError>;
    async fn estimate(&self, conn: &ResolvedAccess, db: &DbName, sel: &TableSelection) -> Result<ByteSize, ConnectorError>;
    async fn dump(&self, conn: &ResolvedAccess, db: &DbName, sel: &TableSelection,
                  out: &mut (dyn AsyncWrite + Unpin + Send), ctx: &RunContext) -> Result<DumpStats, ConnectorError>;
}

#[async_trait]
pub trait FileSource: Send + Sync {
    async fn list(&self, conn: &ResolvedAccess, root: &RemotePath, filter: &PathFilter)
                  -> Result<BoxStream<'_, Result<RemoteEntry, ConnectorError>>, ConnectorError>;
    async fn open(&self, conn: &ResolvedAccess, path: &RemotePath)
                  -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError>;
}

/// Staging de este Mac: donde se construye y se verifica cada versión antes de entregarla.
#[async_trait]
pub trait StagingArea: Send + Sync {
    async fn dir(&self, run: RunId) -> Result<PathBuf, StoreError>;
    async fn free_space(&self) -> Result<ByteSize, StoreError>;
    async fn cleanup(&self, run: RunId) -> Result<(), StoreError>;       // siempre, en Cleanup
}

/// Un destino de guardado (ADR-011). Una implementación por familia: volumen, SFTP, FTP, WebDAV, S3 y OAuth.
#[async_trait]
pub trait DestinationStore: Send + Sync {
    async fn status(&self) -> Result<DestinationStatus, StoreError>;    // conexión, espacio, sistema de ficheros
    async fn begin(&self, path: &RepositoryPath, size: ByteSize) -> Result<Box<dyn Upload>, StoreError>;
    async fn stat(&self, path: &RepositoryPath) -> Result<Option<StoredObject>, StoreError>;
    async fn open(&self, path: &RepositoryPath) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError>;
    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError>;
    async fn scan(&self) -> Result<Vec<ScannedVersion>, StoreError>;    // RebuildCatalog
    async fn remove_orphans(&self) -> Result<u32, StoreError>;          // .partial y subidas a medias
}

/// Una escritura en curso: nada es visible con el nombre definitivo hasta `commit`.
#[async_trait]
pub trait Upload: Send {
    fn writer(&mut self) -> &mut (dyn AsyncWrite + Unpin + Send);
    async fn commit(self: Box<Self>) -> Result<StoredObject, StoreError>;
    async fn abort(self: Box<Self>) -> Result<(), StoreError>;
}

pub trait Archiver: Send + Sync {          // síncrono, se llama dentro de spawn_blocking
    fn begin(&self, out: &Path, opts: &ArchiveOptions) -> Result<Box<dyn ArchiveWriter>, ArchiveError>;
    fn verify(&self, path: &Path, progress: &dyn Fn(u64)) -> Result<Sha256, ArchiveError>;
}

/// Lectura del motor de contenedores (solo lectura; ver ADR-010). Abre una sesión que
/// mantiene la conexión SSH entre muestras.
#[async_trait]
pub trait ContainerProbe: Send + Sync {
    async fn open(&self, conn: &ResolvedAccess) -> Result<Arc<dyn ContainerSession>, ConnectorError>;
}
/// Fase 3 (RF-32): las acciones del usuario. Un puerto aparte: el monitor no lo ve.
#[async_trait]
pub trait ContainerActuator: Send + Sync {
    async fn act(&self, conn: &ResolvedAccess, id: &ContainerId, action: ContainerAction) -> Result<ActionDone, ConnectorError>;
    async fn open_logs(&self, conn: &ResolvedAccess, id: &ContainerId, request: LogsRequest,
                       sink: Arc<dyn LogSink>, cancel: CancellationToken) -> Result<(), ConnectorError>;
}
/// Fase 3: el histórico agregado (`container_metrics`).
#[async_trait]
pub trait MetricsHistoryReader: Send + Sync {
    async fn points(&self, server: ServerId, container: &str, resolution: HistoryResolution, from: DateTime<Utc>)
        -> Result<Vec<MetricsPoint>, RepoError>;
}
#[async_trait]
pub trait ContainerSession: Send + Sync {
    fn host_key(&self) -> Option<HostKeyFingerprint>;
    async fn engine(&self) -> Result<EngineInfo, ConnectorError>;          // versión, nº CPU, memoria total, API o CLI
    async fn list(&self) -> Result<Vec<ContainerObservation>, ConnectorError>;
    async fn stats(&self, id: &ContainerId) -> Result<RawContainerStats, ConnectorError>;
    async fn inspect(&self, id: &ContainerId) -> Result<ContainerDetail, ConnectorError>; // sin variables de entorno
    async fn close(&self);
}

#[async_trait] pub trait HealthProbe: Send + Sync { async fn probe(&self, s: &Server) -> ServerHealth; }
pub trait SecretStore: Send + Sync { /* get / put / delete por SecretRef */ }
pub trait Clock: Send + Sync { fn now(&self) -> DateTime<Utc>; }
pub trait SystemInfo: Send + Sync { fn host_name(&self) -> String; fn model(&self) -> MacModel; }
pub trait PowerGuard: Send + Sync { fn hold(&self) -> PowerAssertion; }   // RAII

/// Cifrado age (§16.1). Síncrono: se llama dentro de spawn_blocking.
pub trait Encryptor: Send + Sync {
    fn encrypt(&self, to: &AgeRecipient, input: &mut dyn Read, output: &mut dyn Write) -> Result<(), CryptoError>;
    fn decrypt(&self, with: &UnlockedIdentity, input: &mut dyn Read, output: &mut dyn Write) -> Result<(), CryptoError>;
    fn new_identity(&self, password: &SecretString) -> Result<(AgeRecipient, EncryptedIdentity), CryptoError>;
    fn unlock(&self, identity: &EncryptedIdentity, password: &SecretString) -> Result<UnlockedIdentity, CryptoError>;
    fn rewrap(&self, identity: &EncryptedIdentity, old: &SecretString, new: &SecretString)
              -> Result<EncryptedIdentity, CryptoError>;
}

/// Montaje y desmontaje de volúmenes (DiskArbitration).
pub trait VolumeWatcher: Send + Sync {
    fn mounted(&self) -> Vec<VolumeInfo>;                    // uuid, nombre, tipo detectado, sistema de ficheros, espacio
    fn subscribe(&self) -> BoxStream<'static, VolumeEvent>;  // Mounted | Unmounted
    fn eject(&self, volume: &VolumeUuid) -> BoxFuture<'_, Result<(), StoreError>>;
}
```

- **Implementado**: `DestinationStore` mantiene la forma `store(fichero, destino, sha256, entrega)` (la escritura atómica `.partial` → *rename*, o temporal → `rename`/`RNFR`, va dentro de cada implementación) y añade `open`, `local_file`, `browse`, `scan` y `file_system`. Puertos nuevos del contexto *Storage* (`application::storage::ports`): `DestinationRepository`, `DestinationStores` (registro de *stores* por destino, con `wait_idle` para expulsar), `VolumeWatcher` (`mounted`, `subscribe`, `locate`, `eject`, `refresh`), `DestinationReader`, `CopyEncryptor` (gancho del cifrado, §16.1), `SyncTrigger` y `DeliveryObserver`. Un *store* que no puede escribir un fichero de ese tamaño responde `StoreError::TooLarge` (FAT32) y uno que rechaza las credenciales, `StoreError::Denied`; ambos son permanentes.
- **Copias incrementales y ancho de banda** (ADR-013). Puertos nuevos; la mecánica del formato vive en el crate `arka-dedup` (§12.4), que la infraestructura adapta a ellos:

```rust
/// Los objetos de `.arka/dedup/` y los árboles de un destino. Lo da el `DestinationStore` de cada familia
/// (`fn objects(&self) -> Option<Arc<dyn RepositoryObjects>>`; `None` = el destino no admite el modo).
#[async_trait]
pub trait RepositoryObjects: Send + Sync {
    /// Escribe `file` (del staging) con el nombre `key` de forma atómica: nada visible con ese nombre
    /// hasta que está completo (los mecanismos de §12.4). Comprueba el tamaño escrito.
    async fn put(&self, key: &ObjectKey, file: &Path, ctx: &TransferContext) -> Result<StoredObject, StoreError>;
    async fn get(&self, key: &ObjectKey, ctx: &TransferContext) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError>;
    async fn get_range(&self, key: &ObjectKey, offset: u64, len: u64, ctx: &TransferContext)
        -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError>;
    async fn stat(&self, key: &ObjectKey) -> Result<Option<StoredObject>, StoreError>;
    /// Todos los objetos bajo un prefijo (`packs/ab/`, `index/`), paginando por dentro.
    async fn list(&self, prefix: &ObjectPrefix) -> Result<Vec<StoredObject>, StoreError>;
    async fn delete(&self, key: &ObjectKey) -> Result<(), StoreError>;   // ausente = Ok
    /// Temporales, subidas a medias (S3) y restos de `put` cortados bajo `.arka/dedup/`.
    async fn remove_orphans(&self) -> Result<u32, StoreError>;
    /// La ruta en este equipo, si es un volumen (lecturas en su sitio).
    fn local_path(&self, key: &ObjectKey) -> Option<PathBuf>;
}

/// Un repositorio deduplicado abierto (infraestructura sobre `arka-dedup` + `RepositoryObjects`).
#[async_trait]
pub trait DedupRepositories: Send + Sync {
    async fn open(&self, destination: &Destination, mode: OpenMode) -> Result<Arc<dyn DedupRepository>, StoreError>;
}
#[async_trait]
pub trait DedupRepository: Send + Sync {
    fn info(&self) -> DedupRepositoryInfo;                                   // repo_id, épocas, cifrado, físico…
    async fn begin_write(&self, run: RunId, key: &DedupKeyHandle) -> Result<Box<dyn DedupWriter>, StoreError>;
    async fn reader(&self, tree: &RepositoryPath) -> Result<Box<dyn ArchiveEntries>, StoreError>;
    async fn missing(&self, tree: &VersionTreeRef) -> Result<MissingChunks, StoreError>; // copias y transferencias
    async fn delete_tree(&self, tree: &RepositoryPath) -> Result<(), StoreError>;
    async fn prune(&self, plan: &PrunePlan, ctx: &TransferContext) -> Result<PruneReport, StoreError>;
    async fn check(&self, sample: CheckSample, ctx: &TransferContext) -> Result<CheckReport, StoreError>;
    async fn refcounts(&self) -> Result<Arc<dyn SharedSpace>, StoreError>;   // §7.5, desde la caché
}
/// Una escritura: ficheros que entran, paquetes que salen; `commit` es el árbol (punto de confirmación).
#[async_trait]
pub trait DedupWriter: Send {
    async fn add_file(&mut self, meta: &FileMeta, data: Box<dyn AsyncRead + Unpin + Send>, ctx: &TransferContext)
        -> Result<FileChunks, StoreError>;
    fn reuse(&mut self, row: &PreviousFile) -> Result<(), StoreError>;     // fila del árbol anterior
    /// Fan-out a otro destino de la tarea (la misma escritura, otros paquetes cifrados).
    fn tee(&mut self, other: Arc<dyn DedupRepository>) -> Result<(), StoreError>;
    async fn commit(self: Box<Self>, tree: &Path, ctx: &TransferContext) -> Result<CommitReport, StoreError>;
    async fn abort(self: Box<Self>) -> Result<(), StoreError>;
}

/// La clave de deduplicación: llavero (`arka/dedup/key`) y `key.age` de los destinos que cifran (§16.1).
#[async_trait]
pub trait DedupKeys: Send + Sync {
    async fn current(&self) -> Result<Option<DedupKeyHandle>, AppError>;   // sin bytes en el dominio
    async fn adopt_from(&self, destination: DestinationId) -> Result<Vec<DedupKeyId>, AppError>; // desbloqueado
    async fn start_fresh(&self) -> Result<DedupKeyId, AppError>;
    async fn seal_into(&self, destination: &Destination) -> Result<(), AppError>; // escribe key.age
}

/// Lee una versión sea cual sea su formato (zip o árbol): restaurar, prueba de restauración,
/// "Versiones en las copias", exportar a zip y, si se deduplican los volcados, el explorador de datos.
#[async_trait]
pub trait VersionReader: Send + Sync {
    async fn open(&self, version: &BackupVersion, from: DestinationId, ctx: &TransferContext)
        -> Result<Box<dyn ArchiveEntries>, StoreError>;
}

/// Límite de ancho de banda (§10.17). La aplicación pide un `Throttle` con los ámbitos de cada operación.
pub trait BandwidthGovernor: Send + Sync {
    fn throttle(&self, scopes: &[BandwidthScope], direction: Direction) -> Option<Arc<dyn Throttle>>;
}
#[async_trait]
pub trait Throttle: Send + Sync {
    async fn acquire(&self, bytes: u64);          // espera hasta tener fichas en todos sus cubos
    fn limit_bps(&self) -> Option<u64>;           // el que manda ahora (progreso y ETA)
}
```

  - `DedupCache` (índice y último árbol de cada tarea en la carpeta de caché, §12.4) es interno de la infraestructura: `DedupRepository` lo usa y la aplicación no lo ve.
  - **LSP**: `RepositoryObjects` tiene su propia **batería de contrato** (volumen, SFTP, FTP, S3 y WebDAV), igual que `DestinationStore`; `DedupRepository` se prueba una vez sobre un `RepositoryObjects` en memoria y otra sobre cada familia (`--ignored`).
  - **Regla de dependencias**: `infrastructure → dedup` y `restore-cli → dedup`; `dedup` no conoce el dominio ni la aplicación (como `engines`). AGENTS.md §2 y §4.1 y `app/tests/architecture.rs` ya lo comprueban.
  - **Detalle de lo implementado (`RepositoryObjects`)**: el puerto vive en `application::storage::objects`. Desviaciones respecto al esquema de arriba:
    - **Quién lo da**: `DestinationStores::objects(destination)` (con una implementación por defecto que responde `Unavailable`), no un método `objects()` de `DestinationStore`. El `DestinationRegistry` construye el *store* y sus objetos a la vez, sobre las mismas conexiones, los guarda juntos en su caché y cuenta sus escrituras con el mismo `WriteGate` (`TrackedObjects`), así que "Expulsar" también espera a los objetos.
    - **Nombres**: `ObjectKey` es una ruta relativa a la raíz del destino con segmentos simples (sin `..`, separadores ni caracteres de control) cuyo **último segmento no empieza por `.`**: los nombres ocultos son los temporales de las escrituras atómicas, que `list` y `stat` nunca muestran. `ObjectPrefix` es una carpeta y `list` devuelve todo lo que hay debajo, recursivo y ordenado por clave.
    - **Añadido**: `put_bytes(key, bytes)` para los objetos pequeños (`repo.json`, candados, segmentos pequeños). `put` y `put_bytes` **sustituyen** un objeto existente de forma atómica (los paquetes se nombran por su contenido; el candado se reescribe). `StoredObject` lleva `modified` cuando el destino lo da: volúmenes, SFTP y FTP en `stat` y en las listas, S3 solo en las listas (`LastModified`), WebDAV nunca. `get_range` devuelve exactamente los bytes pedidos o un error (también si el objeto es más corto: se comprueba el tamaño antes y el lector falla con `UnexpectedEof` si acaba antes); un servidor que ignora el rango (`200` en vez de `206`) se salta en el cliente.
    - **Atomicidad por familia**: volumen, `.<nombre>.arka-<pid>-<n>-<ns>.partial` → copia por bloques de 1 MiB (cancelable) → `fsync` → comprobación del tamaño → *rename* → `fsync` de la carpeta; SFTP y FTP/FTPS, el `write_atomic` de los conectores (el temporal se vacía con `fsync@openssh.com` al cerrarlo si el servidor lo ofrece; `posix-rename` o `RNFR`/`RNTO`) y el tamaño que queda en el servidor; S3, `PutObject` o *multipart* (abortada al fallar o cancelarse); WebDAV, `.<nombre>.arka-<id>.partial` → `MOVE`. En todos, un tamaño final distinto borra el objeto. Escribir un objeto crea la carpeta y el marcador `.arka-repository.json` si faltan, como una versión zip.
    - **`remove_orphans`** se limita a `.arka/dedup/`: borra los temporales ocultos (salvo los de escrituras de este proceso en curso) y, en S3, aborta las subidas *multipart* de más de 15 min que este proceso no está haciendo. Los temporales de los árboles, en `<servidor>/<tarea>/`, los sigue limpiando `DestinationStore::remove_orphans` de la carpeta de la tarea (mismas reglas que los zip: `.partial` y `.sha256` sin su fichero). Las subidas *multipart* sin terminar se listan para **todo el bucket** y se filtran por la carpeta: MinIO solo admite en `ListMultipartUploads` un prefijo vacío o una clave entera (con un prefijo de carpeta no lista nada); el arreglo vale también para la limpieza de las versiones zip.
    - **Candado**: un puerto aparte, `RepositoryLocks` (`acquire`, `refresh`, `release`, con `LockOwner { install_id, host }`, `RepositoryLockKind::{Write, Prune}` y `LockOutcome::{Acquired, Held(LockHolder)}`), con una sola implementación sobre cualquier `RepositoryObjects` (`ObjectLocks`, que lee y escribe el `LockFile` de `arka-dedup`). Si otra instalación tiene un candado vigente, `Held`; los caducados o ilegibles de otras se borran; después escribe el suyo y vuelve a listar: si mientras tanto apareció uno vigente de otra instalación, se retira. Dos que compiten pueden retirarse las dos, pero nunca quedarse las dos con el candado. `refresh` conserva `acquired_at` y responde `Held` (borrando el suyo) si otra lo tomó después de caducar.
    - **Pruebas**: `infrastructure/tests/repository_objects_contract.rs`, la misma batería para las cinco familias (volumen en cada `cargo test`; SFTP con `atmoz/sftp`, FTP con `delfer/alpine-ftp-server`, S3 con MinIO y WebDAV con `rclone serve webdav` como `--ignored`): nada visible antes de confirmar, listas coherentes, rangos exactos, sustitución, borrado, un corte a mitad de un objeto de 12 MiB (nada visible; los restos de un cierre no se listan y `remove_orphans` los borra solo bajo `.arka/dedup/`), las subidas S3 colgadas (las jóvenes se respetan, las viejas se abortan) y el candado (tomar, renovar, caducar, perderlo, `prune`, ilegible).
    - **Uso**: las ejecuciones incrementales, su restauración, la adopción y `RebuildCatalog` (§10.15); la retención y la compactación (§10.16); las copias entre destinos, el sincronizador, las transferencias y «Exportar como zip» (§10.15, issue #35); el `Throttle` de §10.17 llega a través de `TransferContext` (issue #37, ver el detalle de §10.17).
- **ISP**: SFTP implementa `FileSource` + `HealthProbe`; MySQL implementa `DatabaseDumper` + `HealthProbe`; Docker implementa `ContainerProbe` y el probador de accesos (`AccessTester`), pero **no** `HealthProbe`: la salud periódica no debe abrir conexiones a Docker con la monitorización en `Off`. Cada familia de destinos (volumen, SFTP, FTP, WebDAV, S3 y OAuth) implementa `DestinationStore`; el cifrado es un `Encryptor` aparte que envuelve el *stream*, no una variante de cada destino.
- **DIP**: los handlers reciben `Arc<dyn Puerto>` y el *wiring* se hace en `app/src/wiring.rs`.
- **OCP**: un `ConnectorRegistry` resuelve la implementación por `AccessKind`, y un `DestinationRegistry` por `DestinationKind`.
- **LSP**: todas las implementaciones de un puerto pasan la misma batería de pruebas de contrato.

### 11.2 Matriz de conectores

| Acceso | BD | Ficheros | Crate(s) | Fase |
|---|:-:|:-:|---|:-:|
| MySQL / MariaDB | ✅ | | `sqlx` (mysql) o `mysql_async` | 1 |
| SFTP (con bastión opcional) | | ✅ | `russh` + `russh-sftp`; `ssh_tunnel` para el `ProxyJump` | 1 |
| Local (este Mac) | (MySQL local) | ✅ | `tokio::fs`, `walkdir`, `globset` | 1 |
| FTP / FTPS | | ✅ (+ restaurar) | `suppaftp` (async, rustls) | 2 ✔ |
| Túnel SSH para BD | transporte (MySQL y PostgreSQL) | | `russh` (*direct-tcpip*) | 2 ✔ |
| PostgreSQL | ✅ (`pg_dump`, + restaurar con `psql`) | | `tokio::process` + `sqlx` | 2 ✔ |
| SQLite (remota vía SFTP o local) | ✅ (+ restaurar) | | `rusqlite`; `sqlite3` del servidor por SSH `exec` | 3 ✔ |
| Docker por SSH / local | (contenedores: monitor de solo lectura; acciones con su propia lista, fase 3) | | `russh` (*direct-streamlocal*) + `hyper`; alternativa `exec` + CLI `docker` | 2 |
| BD en un contenedor (`docker exec`) | ✅ (MySQL/MariaDB y PostgreSQL, + restaurar; la salida de una consulta va a un sumidero y solo se guarda lo que cabe en `MAX_QUERY_OUTPUT`) | | `russh` (`exec`) o `tokio::process` + CLI `docker` del servidor | 3 ✔ |
| MongoDB (§11.7) | ✅ (`mongodump --archive --gzip`, + restaurar con `mongorestore`) | | cliente propio del protocolo (`OP_MSG`, SCRAM) + `tokio::process`; túnel SSH | 3 ✔ |
| Redis (§11.7) | ✅ (el RDB; restauración guiada) | | cliente RESP propio; `BGSAVE` por túnel SSH + SFTP, o `redis-cli --rdb` | 3 ✔ |
| Volúmenes Docker (§11.7) | | ✅ (+ restaurar al volumen o a una carpeta) | `Mountpoint` por la lista de lectura de Docker; ficheros por SFTP con el login SSH del acceso Docker | 3 ✔ |

Notas de la fase 2 (conectores):

- **FTP / FTPS** (`engines::ftp`): FTP plano (con aviso y candado abierto), FTPS explícito (`AUTH TLS`) e implícito (con `PBSZ 0`/`PROT P`); transferencias binarias en modo pasivo con *NAT workaround*. Listado con `MLSD` si el servidor anuncia `MLST` y, si no, `LIST -a` (formatos Unix y DOS; la fecha de un fichero antiguo solo tiene día). Una conexión hace una transferencia a la vez: el conector guarda las conexiones libres por acceso y cada lector devuelve la suya al terminar; si un `RETR` con `REST` falla, la conexión vuelve al pool con `REST 0` (o no vuelve), para que la siguiente lectura no empiece en el offset viejo y trunque el fichero en silencio. Restaurar: `MKD` carpeta a carpeta y escritura atómica (`STOR` a un temporal, `MFMT` o `MDTM <fecha>`, `SITE CHMOD` y `RNFR`/`RNTO`; los metadatos son *best-effort*: si el servidor no acepta fechas o permisos se avisa y el fichero se renombra igual; si el servidor no sustituye, se borra el anterior). **Certificados**: vale uno de una autoridad pública para ese host; uno autofirmado o de una CA privada se fija por su huella SHA-256 en la primera prueba (TOFU, como SSH, en `Access::Ftp.certificate`).
- **PostgreSQL** (`engines::postgres`): inspección con `sqlx`; volcado con `pg_dump --format=plain --no-owner --no-privileges --clean --if-exists` (`-t "esquema"."tabla"` para una selección; `pg_dump -t` no incluye los tipos ni las funciones que usa la tabla); restauración con `psql --single-transaction -v ON_ERROR_STOP=1` (un fallo o una cancelación no dejan nada a medias). `Only(tablas)` filtra el volcado por sus cabeceras (`-- Name: …; Type: …`): las secciones de esas tablas (índices, secuencias, restricciones y claves foráneas cuyo destino existe) y, al reemplazar, `DROP TABLE … CASCADE` antes y las claves foráneas y vistas dependientes después. Los `SET` que el servidor destino no conoce (p. ej. `transaction_timeout` de un `pg_dump` 17+ ante PostgreSQL 16) se omiten con aviso; de los **meta-comandos** de `psql` solo pasan `\restrict`/`\unrestrict` (lo que escribe `pg_dump`): `\!`, `\o`, `\copy … from program` o `\i` se descartan con aviso estén donde estén en la línea, porque ejecutarían comandos locales desde un volcado manipulado; una barra invertida dentro de un literal, un cuerpo `$$…$$` o un comentario es dato y no se toca (el filtro lleva el mismo estado léxico que `psql`). La contraseña va en `PGPASSWORD` y el TLS en `PGSSLMODE`; nunca en la línea de comandos. `pg_dump` y `psql` se buscan en `ARKA_PG_BIN_DIR`, `PATH`, Homebrew (`libpq`, `postgresql@N`), Postgres.app, `/usr/lib/postgresql/*` y el instalador de Windows; `pg_dump` debe ser igual o más nuevo que el servidor y, si falta, el error dice cómo instalarlo (`brew install libpq`). La prueba de acceso indica qué `pg_dump` se usará.
- **Túnel SSH** (`engines::ssh_tunnel`): cada operación (volcado, restauración, prueba, explorador y salud) abre su propio túnel en un puerto efímero de `127.0.0.1` y lo cierra al acabar, fallar o cancelarse. La huella del bastión sigue el TOFU de SFTP (`TrustHostKey` con `kind: mysql | postgres`); la salud de un túnel sin confirmar solo abre TCP al bastión. A través del túnel, `VerifyIdentity` comprueba la CA pero no el nombre (es `127.0.0.1`). El túnel entra por SSH en el propio servidor o en un bastión (con su login o el del acceso SFTP) y desde allí conecta con `db_host` (por defecto `127.0.0.1` por el propio servidor; el host del servidor por un bastión, como los túneles anteriores), §6.2. `TestTunnel` abre solo el túnel ("Probar SSH").
- **SFTP por un bastión** (`SftpJump`, §6.2): el conector SFTP añade al `SftpConnInfo` un `jump` opcional; `engines::sftp` abre ese túnel con `ssh_tunnel` y conecta a su extremo local, manteniéndolo vivo mientras la sesión (o un lector abierto) lo necesite. El handshake SSH con el SFTP es extremo a extremo, así que la huella del destino se comprueba aparte de la del bastión; una copia exige las dos. `TestAccess` informa primero del bastión (`jump: true`) y después del destino.

Notas de la fase 3 (BD en contenedores, `engines::docker::db_exec`, `DockerExecConnector`): `docker [-H unix://<socket>] exec -i <contenedor> sh -c <guion>` sobre la conexión SSH del acceso Docker (o en este Mac). El guion es fijo y lee la contraseña de la **primera línea de la entrada estándar** (`MYSQL_PWD` / `PGPASSWORD` solo dentro del contenedor; nunca en una línea de comandos ni en `docker inspect`). Volcado: `mariadb-dump` o, si no existe, `mysqldump --set-gtid-purged=OFF` con `--single-transaction --routines --triggers --events --hex-blob --no-tablespaces` (las tablas sin datos van en una segunda pasada `--no-data`), o `pg_dump --format=plain --no-owner --no-privileges --clean --if-exists`. Restauración: `mariadb`/`mysql` o `psql --single-transaction -v ON_ERROR_STOP=1` (con `CREATE DATABASE` antes en una BD nueva), siempre la BD completa. Las tablas y filas del volcado se cuentan al vuelo (marcadores de `mysqldump` y tuplas de sus `INSERT`; `COPY` de `pg_dump`). Requiere la CLI `docker` en el servidor y su usuario en el grupo `docker`.

Notas de la fase 3 (SQLite, ADR-007; `engines::sqlite`, `SqliteConnector`): un recurso de BD puede ser un **fichero SQLite** de este equipo (también en un volumen extraíble, §6.3.1) o de un servidor por SFTP: `Source::Database { file: Some(SqliteFile { path, volume? }), access: Local | Sftp, database: <nombre del fichero> }`; el título del recurso y su carpeta del repositorio salen de la ruta. No tiene credenciales propias: se lee con el login del acceso. El `CREATE` de cada tabla, vista, índice o trigger se ejecuta solo tras validarlo (`safe_schema_sql`): debe empezar por `CREATE`, no puede llevar `ATTACH`/`DETACH`, `PRAGMA`, `VACUUM` ni `load_extension`, una tabla virtual solo admite módulos normales de SQLite (`fts3/4/5`, `rtree`, `dbstat`) y, salvo un trigger, un solo `;` final: el `sqlite_schema.sql` de una versión no es de fiar. `ConnectorRegistry` resuelve el `SqliteConnector` (`DatabaseDumper` + `DatabaseRestorer`) para `Local` y `Sftp`, y `ResolvedAccess::with_sqlite_file(ruta)` le dice qué fichero (la ruta actual, ya resuelta si está en un volumen extraíble).

- **Copia coherente**. En este equipo, `VACUUM INTO` desde una conexión de solo lectura a una carpeta de trabajo privada (`<temp>/arka-sqlite/<id>`, `0700`, borrada siempre): una sola transacción de lectura, así que ve un único estado aunque otro proceso escriba (con WAL sigue escribiendo; en modo *rollback journal* espera hasta 30 s). Por SFTP: si el login puede ejecutar comandos y el servidor tiene `sqlite3`, se crea un fichero temporal vacío con permisos `0600` junto a la BD (o en `/tmp` si su carpeta no se puede escribir o tiene comillas), `sqlite3 -batch -bail <bd> ".timeout 30000" ".backup '<temporal>'"` lo llena con la API de copia en línea, se descarga y se borra **siempre** (también al fallar o cancelar); el programa y sus argumentos van separados (`ssh_exec`, §11.6) y el comando `.backup` solo lleva la ruta temporal que elige Arka. Si no hay `sqlite3` (127) o el servidor no permite `exec`, se descargan el fichero y su diario (`-wal`, `-journal`; el `-shm` es un índice que SQLite reconstruye), se abren en local para aplicar el WAL o deshacer la transacción a medias y se hace `VACUUM INTO`; la versión queda **con avisos** (`SqliteCopyNotConsistent`: «si la base de datos se estaba escribiendo, puede no ser coherente; instala sqlite3»), a través del nuevo `DumpStats.warnings`.
- **Selección**: `Only(tablas)` guarda un fichero nuevo solo con esas tablas (con sus índices y *triggers*) y `exclude_data` las vacía; con todas las tablas se guarda la copia entera.
- **Qué contiene** (asistente e índice): tablas, vistas y *triggers* de `sqlite_schema` (sin las internas `sqlite_*`), filas, bytes de cada tabla con sus índices (`dbstat`), su `CREATE` y el SHA-256 de sus filas. `BrowseSource { sqliteFile }` lo lee en su sitio en este equipo y desde una copia por SFTP.
- **Restaurar** (`RestoreTarget::Database { file: Some(ruta) }`): a un **fichero nuevo** (no puede existir) o **reemplazando** el original (confirmando su nombre, con copia previa como cualquier BD). La versión se recibe en la carpeta de trabajo y se comprueba (`PRAGMA quick_check`) antes de tocar nada; con algunas tablas se construye un fichero nuevo con ellas o, al reemplazar, se sustituyen en una copia coherente del fichero actual. Se escribe de forma atómica (temporal junto al destino → *rename*, en local o por SFTP) y, al reemplazar, se borran antes `-wal`, `-shm` y `-journal` del fichero viejo (un WAL antiguo se aplicaría sobre la BD nueva); el resultado avisa de que hay que reiniciar la aplicación que la tuviera abierta. `Validating` cuenta las filas en el fichero escrito (por SFTP, descargándolo). Deshacer una `CreateNew` borra el fichero y sus diarios.
- **Explorador de datos**: el `SqliteFileConverter` (motor `DbEngine::Sqlite`) copia el `.sqlite` de la versión al espacio de trabajo y describe sus tablas, columnas, índices, vistas y *triggers*: no hay conversión y las vistas funcionan.
- **Configuración XML** (§9.5): el atributo `file` de `<source>` (sin el volumen, como los orígenes de ficheros).
- **UI**: en el asistente, con el tipo *Base de datos*, «Servidor de BD | Fichero SQLite» si el servidor tiene ambos (solo SFTP o este equipo: directamente fichero); ruta escrita o elegida en las carpetas del servidor, donde se marcan los `.sqlite`, `.db`, `.sqlite3` y `.db3`, y la selección de tablas de siempre. En la restauración, «Crear un fichero nuevo» (propone `<nombre>_restaurada_<fecha>.<ext>` junto al original) o «Reemplazar <ruta>», confirmando el nombre del fichero.
- **Pruebas**: copia coherente con un escritor concurrente, el WAL descargado se aplica, ida y vuelta volcar → restaurar con las mismas filas y huellas (local), y por SFTP con y sin `sqlite3` en el servidor (`sqlite_sftp_e2e`, `--ignored`).

Otros crates: `zip` (Deflate/Zstd), `age` (cifrado), `hyper` + `rustls` (S3 y WebDAV, ADR-011 enmienda), `rcgen` (certificado desechable del tramo local del proxy de fijación TLS de MySQL y PostgreSQL, §16), `sha2`, `croner` (cron), `keyring` (llavero), `secrecy`, `keepawake`, `tauri-plugin-autostart`, `tauri-plugin-notification`.

### 11.3 Volcado nativo MySQL

1. `SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ; START TRANSACTION WITH CONSISTENT SNAPSHOT;`
2. Cabecera: versión, `SET NAMES utf8mb4`, `FOREIGN_KEY_CHECKS=0` y `SQL_MODE`.
3. Por tabla: `SHOW CREATE TABLE` → `DROP TABLE IF EXISTS` + DDL; después `SELECT` en *streaming* → `INSERT` multi-fila (lotes de ~1 MB) con el escapado correcto (binarios `0x…`, `NULL`, fechas, decimales y JSON).
4. Vistas al final; triggers, rutinas y eventos opcionales.
5. `COMMIT` y estadísticas por tabla (filas, bytes y tiempo) para el panel de datos del recurso.
6. **Prueba de ida y vuelta** obligatoria (§18).

### 11.4 Matriz de destinos

| Destino | Familia | Crate(s) | Escritura atómica | Fase |
|---|---|---|---|:-:|
| Este Mac | volumen | `tokio::fs` | `.partial` → *rename* | 1 |
| Disco externo · pendrive | volumen | `tokio::fs` + DiskArbitration | `.partial` → *rename* | 2 |
| NAS (SMB/NFS) | volumen de red | `tokio::fs` + NetFS para montarlo | `.partial` → *rename* | 2 |
| SFTP | remoto | `russh` + `russh-sftp` | nombre temporal → `posix-rename` | 2 |
| FTP / FTPS | remoto | `suppaftp` | nombre temporal → `RNFR`/`RNTO` | 2 |
| Amazon S3 · Cloudflare R2 · Backblaze B2 · Wasabi · MinIO | remoto | `arka_engines::cloud::s3` (`hyper` + `rustls`, Signature V4) | `PutObject` hasta 8 MiB; *multipart* → `CompleteMultipartUpload` (abortada si falla) | 3 ✔ |
| WebDAV / Nextcloud | remoto | `arka_engines::cloud::webdav` (`hyper` + `rustls`, Basic) | `.<nombre>.arka-<id>.partial` → `MOVE` (`Overwrite: F`) | 3 ✔ |
| Google Drive · Dropbox · OneDrive | remoto (OAuth 2) | `opendal` (`services-gdrive`, `-dropbox`, `-onedrive`) | sesión de subida reanudable | 4 |
| Cifrado (cualquier destino) | — | `age` | — | 2 |

**Detalle de lo implementado**

- **Cliente** (`arka_engines::cloud`): HTTP/1.1 sobre TLS (`rustls` con `ring` y las raíces de Mozilla; sin redirecciones ni proxys), conexiones reutilizadas hasta 15 s, 15 s para conectar, 60 s para la cabecera de una respuesta pequeña y 60 s de silencio como máximo en una descarga. Ninguna cabecera va a los logs (la firma es una credencial). Reintentos (4 intentos, de 0,4 a 8 s con *jitter*) de los errores transitorios: red, tiempos, `408`, `429`, `5xx` y los códigos `SlowDown`, `InternalError`, `RequestTimeout`. Clasificación: `401` y los códigos de credenciales (`InvalidAccessKeyId`, `SignatureDoesNotMatch`, `RequestTimeTooSkewed`…) → credenciales; `403` → permisos; `404` → no existe (el del bucket o la colección es permanente, `StoreError::Denied`); `409`/`412` → ya existe; `413`/`EntityTooLarge` → `TooLarge`; `507`/`QuotaExceeded` → `DiskFull`.
- **S3**: Signature V4 por cabeceras (probada con el ejemplo de la documentación de AWS), *path-style* o *virtual-hosted*. Hasta 8 MiB, un `PutObject` con `x-amz-checksum-sha256`; por encima, *multipart* con partes de 8 MiB o más (para no pasar de 9 000 partes), 3 en paralelo (24 MiB de memoria), cada una leída en un hilo bloqueante con su SHA-256 firmado en `x-amz-content-sha256`; se aborta si una parte falla o se cancela. Un `200` de `CompleteMultipartUpload` con `<Error>` dentro cuenta como error. Un proveedor que rechaza `x-amz-checksum-sha256` (`InvalidArgument`, `NotImplemented`, `501`) recibe desde entonces las subidas sin ella.
- **`checksum()` honesto**: solo el SHA-256 que el servicio guarda del objeto entero (`HEAD` con `x-amz-checksum-mode: ENABLED`, sin la forma compuesta `…-N` de un *multipart*). En un objeto *multipart* o en WebDAV es `None`: valen la firma de cada parte, la compleción atómica y el tamaño comprobado, como en SFTP y FTP.
- **Restos de una subida**: `remove_orphans` borra los `.partial` y los `.sha256`/índices sin versión de la carpeta de la tarea y, en S3, aborta con `ListMultipartUploads` las subidas sin terminar de esa carpeta, salvo las que este proceso tiene en curso y las de menos de 15 min (podrían ser de otra entrega).
- **WebDAV**: `PROPFIND` (`Depth: 0`/`1`; el recorrido completo va carpeta a carpeta porque `Depth: infinity` suele estar prohibido), `MKCOL` de las carpetas que faltan, `PUT` en *streaming* desde el fichero, `MOVE` con `Overwrite: F` (un `412` es "ya existe") y `DELETE`. Las rutas se codifican segmento a segmento. Un `href` que, tras decodificar (`%2e%2e` incluido), lleva `.` o `..` o sale de la colección se ignora: un servidor hostil no puede hacer que la retención borre fuera de la carpeta del destino.
- **Pruebas**: la batería de contrato (`infrastructure/tests/destination_contract.rs`, con `contract_extras`: ficheros de `.arka/` y la honestidad de `checksum`) pasa con MinIO (`cgr.dev/chainguard/minio`: la imagen `minio/minio` ya no se publica en Docker Hub) y con el servidor WebDAV de `rclone/rclone` (`--ignored`); además una subida *multipart* con progreso, una cancelada (ni objeto ni subida pendiente), una subida abandonada que `remove_orphans` aborta, credenciales y bucket erróneos (`Denied`). El e2e `app/tests/cloud_destinations_e2e.rs` (`--ignored`) cubre una copia a MinIO, MinIO parado (copia pendiente) y de vuelta (el sincronizador la entrega), una restauración leída de MinIO, MinIO como principal, un destino S3 cifrado (`.zip.age`, restaurado tras desbloquearlo) y la transferencia de un pendrive a MinIO.

---

### 11.5 Puertos de restauración

```rust
#[async_trait]
pub trait DatabaseRestorer: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    async fn database_exists(&self, conn: &ResolvedAccess, db: &DbName) -> Result<bool, ConnectorError>;
    async fn restore(&self, conn: &ResolvedAccess, db: &DbName, mode: &DbRestoreMode, tables: &TableFilter,
                     sql: Box<dyn AsyncRead + Unpin + Send>, ctx: &TransferContext) -> Result<DbRestoreStats, ConnectorError>; // = restore_tracked sin mirar la creación
    // `created` se marca solo cuando esta llamada creó la BD de una CreateNew (también si después falla):
    // MySQL/MariaDB y PostgreSQL tras su CREATE DATABASE, MongoDB al arrancar mongorestore tras comprobar
    // que el nombre está libre, SQLite al confirmar el fichero nuevo (nunca sobre uno que ya existe) y las
    // BD en contenedores tras un CREATE DATABASE aparte del volcado.
    async fn restore_tracked(&self, conn: &ResolvedAccess, db: &DbName, mode: &DbRestoreMode, tables: &TableFilter,
                     sql: Box<dyn AsyncRead + Unpin + Send>, ctx: &TransferContext,
                     created: &DatabaseCreation) -> Result<DbRestoreStats, ConnectorError>;
    async fn count_rows(&self, conn: &ResolvedAccess, db: &DbName, tables: &[String]) -> Result<Vec<(String, u64)>, ConnectorError>; // Validating
    async fn drop_database(&self, conn: &ResolvedAccess, db: &DbName) -> Result<(), ConnectorError>; // solo para deshacer una CreateNew propia
}

#[async_trait]
pub trait FileWriter: Send + Sync {              // SFTP, FTP y local
    fn supports(&self, access: AccessKind) -> bool;
    async fn check_writable(&self, conn: &ResolvedAccess, dir: &RemotePath) -> Result<(), ConnectorError>;
    async fn exists(&self, conn: &ResolvedAccess, path: &RemotePath) -> Result<Option<RemoteStat>, ConnectorError>;
    async fn create_dir_all(&self, conn: &ResolvedAccess, path: &RemotePath) -> Result<(), ConnectorError>;
    async fn write_atomic(&self, conn: &ResolvedAccess, path: &RemotePath, meta: &EntryMeta,
                          data: Box<dyn AsyncRead + Unpin + Send>, ctx: &TransferContext) -> Result<u64, ConnectorError>;
}

#[async_trait]
pub trait ArchiveReader: Send + Sync {           // entradas de una versión, ya comprobadas contra zip slip
    async fn open(&self, version: &Path) -> Result<Box<dyn ArchiveEntries>, ArchiveError>;
}
#[async_trait]
pub trait ArchiveEntries: Send + Sync {
    fn entries(&self) -> &[ArchiveEntryInfo];   // ruta relativa segura, tipo (fichero, carpeta, enlace), tamaño, fecha y modo
    async fn read(&self, index: usize) -> Result<Box<dyn AsyncRead + Unpin + Send>, ArchiveError>; // streaming; CRC al final
    async fn manifest(&self) -> Result<Option<VersionManifest>, ArchiveError>;
}

// Además:
// - DestinationStore::open(path) y DestinationStore::local_file(path) (lectura de una versión, Fetching);
// - RestoreRegistry (restorers y writers por tipo de acceso, como ConnectorRegistry);
// - RestoreRepository (escritura) y RestoreReader (historial, rm_restores);
// - RestoreExecutor (submit/cancel de trabajos) y ServerSlots (plazas por servidor), ambos del RunExecutor;
// - BackupLauncher (la copia previa: RunPlanNow a través del CommandBus).
```

En `engines`: un `mysql_restore` que divide el `.sql` en sentencias en *streaming* (`SqlSplitter`: comillas con escapes y comillas dobladas, comentarios `--`, `#` y `/* */`, comentarios ejecutables `/*! */` y `/*M! */`, y `DELIMITER`), filtra las secciones de un volcado de Arka por sus marcadores (`-- Table structure for table …`) y lo ejecuta sin depender del cliente `mysql`; `archive::ZipReader`, que lee las entradas en *streaming* desde un hilo bloqueante que mantiene el zip abierto; y escritura atómica SFTP (`sftp_write`: `mkdir -p`, temporal + `rename`, `setstat` de fechas y permisos), FTP (`ftp::write`: `MKD`, temporal + `RNFR`/`RNTO`, `MFMT` y `SITE CHMOD`) y local (`local_write`). PostgreSQL se restaura con `psql` (`postgres::restore` y su filtro por tablas `postgres::filter`).

### 11.6 Puertos de ejecución remota, Git y terminal

```rust
#[async_trait]
pub trait RemoteCommand: Send + Sync {          // SSH exec o proceso local; nunca a través de un shell
    fn supports(&self, access: &AccessKind) -> bool;
    async fn run(&self, conn: &ResolvedAccess, cwd: Option<&RemotePath>, program: &str, args: &[String],
                 limits: &ExecLimits, ctx: &TransferContext) -> Result<ExecOutput, ConnectorError>;
}

#[async_trait]
pub trait GitReader: Send + Sync {              // Commands (git en el servidor) o ReadOnly (gix sobre .git descargado)
    async fn detect(&self, conn: &ResolvedAccess, roots: &[RemotePath], depth: u8) -> Result<Vec<RemotePath>, ConnectorError>;
    async fn status(&self, conn: &ResolvedAccess, repo: &RemotePath) -> Result<GitStatus, ConnectorError>;
    async fn graph(&self, conn: &ResolvedAccess, repo: &RemotePath, page: GraphPage) -> Result<CommitGraph, ConnectorError>;
    async fn commit(&self, conn: &ResolvedAccess, repo: &RemotePath, sha: &CommitId) -> Result<CommitDetail, ConnectorError>;
}

#[async_trait]
pub trait GitOperator: Send + Sync {            // solo en modo Commands
    async fn preview(&self, conn: &ResolvedAccess, repo: &RemotePath, op: &GitOperation) -> Result<OperationImpact, ConnectorError>;
    async fn apply(&self, conn: &ResolvedAccess, repo: &RemotePath, op: &GitOperation, ctx: &TransferContext) -> Result<GitOperationResult, ConnectorError>;
}

#[async_trait]
pub trait TerminalHost: Send + Sync {           // PTY por SSH (russh) o local (portable-pty)
    fn supports(&self, access: AccessKind) -> bool;
    async fn open(&self, conn: &ResolvedAccess, cwd: Option<&RemotePath>, size: TermSize,
                  sink: Arc<dyn TerminalSink>) -> Result<Box<dyn TerminalSession>, ConnectorError>;
}
// TerminalSession: write(bytes), resize(size) y close() (idempotente).
// TerminalSink: output(bytes) y, una sola vez, ended(Exited { code } | Lost { reason }). La
// aplicación no tiene runtime: en vez de un stream que tuviera que leer, el adaptador empuja la
// salida al sink desde su propia tarea.

#[async_trait]
pub trait RemoteFs: Send + Sync {               // explorador: SFTP, FTP/FTPS y local
    fn supports(&self, access: AccessKind) -> bool;
    async fn home(&self, conn: &ResolvedAccess) -> Result<RemotePath, ConnectorError>;   // SFTP `realpath .`, FTP `PWD`, el home local
    async fn list(&self, conn: &ResolvedAccess, dir: &RemotePath) -> Result<Vec<RemoteEntry>, ConnectorError>;
    async fn stat(&self, conn: &ResolvedAccess, path: &RemotePath) -> Result<Option<RemoteStat>, ConnectorError>; // None: no existe
    async fn read(&self, conn: &ResolvedAccess, path: &RemotePath, range: Option<ByteRange>)
                  -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError>;
    async fn write_atomic(&self, conn: &ResolvedAccess, path: &RemotePath, meta: &EntryMeta,
                          data: Box<dyn AsyncRead + Unpin + Send>, expect: Precondition,
                          ctx: &TransferContext) -> Result<RemoteStat, ConnectorError>;
    async fn create_dir(&self, conn: &ResolvedAccess, path: &RemotePath) -> Result<(), ConnectorError>;
    async fn rename(&self, conn: &ResolvedAccess, from: &RemotePath, to: &RemotePath, overwrite: bool) -> Result<(), ConnectorError>;
    async fn remove(&self, conn: &ResolvedAccess, path: &RemotePath, recursive: bool, ctx: &TransferContext) -> Result<RemoveStats, ConnectorError>;
}
// Precondition: Any | NotExists | Unchanged { size, mtime, sha256? } → detección de conflictos al guardar.
// Contrato (batería `infrastructure/tests/remote_fs`, igual para local, SFTP, FTP y FTPS):
// - `write_atomic` en dos fases sobre las escrituras atómicas de los motores (`write_temp` → comprobación →
//   `commit_temp`/`discard_temp`): la precondición se comprueba antes de escribir y otra vez justo antes del
//   *rename*; un conflicto, un error o una cancelación dejan el destino intacto y sin temporales. Un fichero que
//   se reemplaza conserva sus permisos si no se dan otros.
// - `rename` sin `overwrite` nunca pisa (`Conflict`); `create_dir` de un nombre que existe es `Conflict`
//   (nueva clase `ConnectorErrorKind::Conflict`, no transitoria).
// - `remove` de una carpeta con contenido exige `recursive`; los enlaces simbólicos se borran, no se siguen; la
//   cancelación se comprueba entre entradas.
// Las rutas son `RemotePath` (absolutas, normalizadas, sin `..` ni caracteres de control).

#[async_trait]
pub trait DumpConverter: Send + Sync {          // volcado MySQL/MariaDB o PostgreSQL → SQLite
    fn supports(&self, engine: DbEngine) -> bool;
    async fn convert(&self, sql: Box<dyn AsyncRead + Unpin + Send>, target: &Path, opts: &ConvertOptions,
                     ctx: &TransferContext) -> Result<ConversionReport, ConnectorError>;
}
// ConvertOptions: tablas (todas o algunas), filas máximas por tabla (muestra) y crear índices (sí/no).
// ConversionReport: por tabla, columnas (tipo original, tipo SQLite y ColumnKind), clave primaria, índices
// (creados o no), filas, muestra (sí/no), CREATE original y avisos; objetos no convertidos (vistas, rutinas,
// triggers, eventos y tipos enumerados) con su SQL. Progreso: bytes = SQL leído, items = filas (acumuladas),
// current_item = la tabla. DumpConverters resuelve el conversor por motor (OCP).

#[async_trait]
pub trait SqlSandbox: Send + Sync {             // SQLite temporal, abierta SIEMPRE en solo lectura
    async fn tables(&self, db: &Path) -> Result<Vec<SandboxTable>, ConnectorError>;
    async fn browse(&self, db: &Path, req: &BrowseTableRequest) -> Result<RowPage, ConnectorError>;  // orden, filtros, página
    async fn query(&self, db: &Path, sql: &str, limits: &QueryLimits) -> Result<QueryResult, ConnectorError>;
    async fn cell(&self, db: &Path, table: &str, rowid: i64, column: &str) -> Result<Option<SqlValue>, ConnectorError>; // inspector
}
// QueryLimits: tiempo máximo, filas máximas, caracteres por celda y el token de "Detener".
// QueryResult.outcome: Rows | ReadOnly | Error | Timeout | Stopped (respuestas para el usuario, no fallos).

#[async_trait]
pub trait ExplorerWorkspace: Send + Sync {      // staging/explore/<id>.sqlite (carpeta 0700)
    async fn database(&self, explorer: &str) -> Result<PathBuf, StoreError>;
    async fn free_space(&self) -> Result<ByteSize, StoreError>;
    async fn remove(&self, explorer: &str) -> Result<(), StoreError>;   // al cerrar
    async fn purge(&self) -> Result<u32, StoreError>;                   // al arrancar y al cerrar Arka
    async fn size(&self, explorer: &str) -> Result<Option<ByteSize>, StoreError>;
}

pub trait ExplorerRuntime: Send + Sync {        // conversiones en segundo plano, 1 a la vez
    fn submit(&self, explorer: &str) -> Result<(), AppError>;
    fn cancel(&self, explorer: &str) -> bool;
}
```

- `ExecLimits`: tiempo máximo, tamaño máximo de salida y variables de entorno fijas (`LC_ALL=C`, `GIT_TERMINAL_PROMPT=0`, `GIT_PAGER=cat`), para que `git` nunca se quede esperando una contraseña o un paginador.
- Saber si se pueden ejecutar comandos se comprueba al probar el acceso: un `exec` de `git --version`. El resultado se guarda como **capacidad** del acceso (`can_exec`, `git_version`).

### 11.7 Orígenes adicionales

| Origen | Copia | Restauración | Notas |
|---|---|---|---|
| **MongoDB** (`Access::Mongo`) | `mongodump --archive --gzip` en *streaming* a `staging/<run>/<db>.archive.gz` (por red, TLS opcional, o por túnel SSH), con `--oplog` en *replica sets* para que sea consistente | `mongorestore --archive --gzip` en una BD nueva o reemplazando (`--drop`), con las mismas confirmaciones que MySQL | Binarios buscados como `pg_dump` (§11.2); el índice guarda las colecciones con su recuento de documentos y tamaño |
| **Redis** (`Access::Redis`) | por SSH: `BGSAVE`, espera a que `LASTSAVE` cambie y copia el `dump.rdb` (ruta de `CONFIG GET dir`/`dbfilename`); si no hay SSH, `redis-cli --rdb` por red (su `stderr` se drena en paralelo: un aviso grande nunca bloquea `wait`) | guiada: sube el RDB al servidor, con instrucciones para pararlo y sustituir el fichero (Arka no reinicia servicios) | Con `requirepass`/ACL; la contraseña al llavero |
| **Volúmenes Docker** (`Source::DockerVolume`) | por SSH, el contenido de `/var/lib/docker/volumes/<vol>/_data` (o el `Mountpoint` de `docker volume inspect`) con el flujo de ficheros; opción **pausar el contenedor** (`docker pause` → copia → `docker unpause`, siempre se reanuda) para que sea consistente | como ficheros, al mismo volumen o a una carpeta | Requiere acceso Docker (ADR-010) y permiso de lectura en la ruta del volumen; pausar sale de la lista blanca de solo lectura de forma explícita y queda en la auditoría |
| **Ficheros abiertos en Windows** | instantánea **VSS** del volumen de origen local al empezar (`IVssBackupComponents`), se lee desde la instantánea y se libera en `Cleanup` | — | Necesita permisos de administrador: si no los hay, se copia sin instantánea y los ficheros bloqueados son avisos (§10.3). *Implementado*: puerto `SourceSnapshots` (el *pipeline* lo pide en `Preparing` para los orígenes de ficheros `Local` y la suelta al empezar `Cleanup`), `HostSourceSnapshots` y `arka_platform::vss` (`VSS_CTX_FILE_SHARE_BACKUP`, no persistente, por la *vtable* de `IVssBackupComponents`, ADR-012). El conector local **lee** —nunca escribe— a través de la instantánea **de su propia ejecución** y el listado conserva las rutas originales. **Cada ejecución toma la suya**, aunque otra del mismo volumen ya tenga una: si la compartiera, una ejecución que empieza después leería los ficheros como estaban antes de empezar (una carpeta que ha vuelto seguiría sin estar). La instantánea viaja con la ejecución hasta el conector (`ResolvedAccess::reading_through`, con una referencia débil: la libera la guarda de `Cleanup`) y nunca se busca por volumen, así que una vista previa o un listado fuera de una copia leen el disco real. Sin permisos, aviso `SnapshotUnavailable`. La toma real solo compila en Windows; la parte pura (volumen de una ruta, ruta dentro de la instantánea, una instantánea por ejecución y su liberación con la guarda) tiene pruebas en todos los sistemas |

**Detalle de lo implementado**

- **MongoDB** (`Access::Mongo { port, user, secret, tls, tunnel, auth_source }`, `engines::mongo`, `MongoConnector`). Inspección, prueba, recuentos y validación con un **cliente propio del protocolo** (`OP_MSG`, MongoDB 3.6+; SCRAM-SHA-256 y SCRAM-SHA-1 según `saslSupportedMechs`; TLS con `rustls`), sin depender de `mongosh`; el decodificador BSON limita la profundidad de documentos y arrays (110; MongoDB admite 100), así que una respuesta hostil no desborda la pila. Copia: `mongodump --archive --gzip` a `staging/<run>/<db>.archive.gz` (entrada `db/<db>.archive.gz` de la versión; el nombre lo da `DatabaseDumper::dump_file_name`). La contraseña **nunca** va en la línea de comandos: los binarios la leen de un `--config` YAML escrito con `0600` en una carpeta privada (`0700`) que se borra al terminar (`cli_tools::PrivateDir`, creado con `create_dir` —falla si el nombre ya existe, sin seguir un enlace simbólico plantado— y ficheros `O_EXCL` `0600`). Un recurso es una base de datos, o `*` = **toda la instancia**: `mongodump` rechaza `--oplog` junto a `--db`, así que `--oplog` (punto en el tiempo exacto) solo se usa al copiar la instancia entera de un *replica set* (detectado con `hello.setName`); una base suelta de un *replica set* se copia sin él (queda en el log). Una selección de colecciones se traduce a `--excludeCollection` de las demás. El índice y el manifiesto guardan cada colección como una «tabla» (`kind = collection`) con sus documentos, su tamaño y su tamaño en disco e índices (`collStats`, o `count` si falla), contados **antes** del volcado. TLS: `Disabled` o `Required` (`--ssl --tlsInsecure`); `VerifyIdentity` comprueba el certificado (por un túnel, sin el nombre); `Preferred` no existe en estas herramientas y se guarda como `Disabled`. Restauración: `mongorestore --archive --gzip --stopOnError` con `--nsFrom '$db$.$coll$' --nsTo '<destino>.$coll$'` (una BD nueva o con otro nombre), `--drop` al reemplazar (la misma confirmación escrita que MySQL) y `--nsInclude '*.<colección>'` para `Only`. Una copia de la instancia entera solo puede reemplazarla, con `--oplogReplay` si su preludio (leído de los primeros bytes del `.archive.gz`) trae el oplog. `Validating` cuenta los documentos de cada colección con el cliente. Binarios buscados como `pg_dump` (`cli_tools`): `ARKA_MONGO_BIN_DIR`, `PATH`, Homebrew (`mongodb-database-tools`), MacPorts y `C:\Program Files\MongoDB\Tools`; si faltan, el error dice cómo instalarlos y la prueba de acceso dice cuál se usará.
- **Redis** (`Access::Redis { port, user?, secret?, copy }`, `engines::redis`, `RedisConnector`). `copy = SftpCredentials` (como el Docker de §6.2: usa el login, los secretos y la huella del acceso SFTP del servidor, que no se puede quitar mientras tanto; `Server::effective_access` lo resuelve a `RedisCopy::Ssh`) o `Network`. Por SSH: un túnel a `127.0.0.1:<puerto>` del servidor, un **cliente RESP propio** (`AUTH [usuario] contraseña`), `BGSAVE` y espera a que `LASTSAVE` cambie (cada 500 ms, como mucho 30 min; si ya había un guardado en curso, lo espera y lanza el suyo; si el último guardado se hizo en este mismo segundo según `TIME`, espera al siguiente; `rdb_last_bgsave_status:err` es un fallo, también en cuanto un guardado fallido termina sin mover `LASTSAVE`, sin esperar al límite), y después `CONFIG GET dir` + `dbfilename` y la copia del RDB por SFTP. Por la red: `redis-cli -h … -p … [--user …] --no-auth-warning --rdb <fichero privado>` con la contraseña en `REDISCLI_AUTH` (nunca en los argumentos). El recurso es siempre el RDB entero (`redis`, entrada `db/dump.rdb`); sus «tablas» son las bases lógicas (`db0`, `db1`…) con sus claves (`INFO keyspace`). Tránsito: por SSH, candado cerrado; por la red, abierto. **Restauración guiada**: necesita la copia por SSH; Arka sube el RDB junto al actual como `<dbfilename>.arka-restore` (escritura atómica por SFTP, `0600`) y el resultado (un aviso del elemento y el log) explica cómo detener Redis, sustituir el fichero y arrancarlo; nada se reemplaza (`CreateNew` con el nombre `redis`, `database_exists` siempre falso).
- **Volúmenes Docker** (`Source::Files { access: Docker, docker_volume: Some(DockerVolumeSource { name, pause_containers }), root: <punto de montaje por defecto> }`): igual que RF-33 puso el contenedor en `Source::Database`, el volumen es un origen de ficheros más (no una variante `Source::DockerVolume`), así que hereda los filtros, `.arkaignore`, el índice y la restauración de ficheros. La carpeta del repositorio es `files-<volumen>`. En cada ejecución, el puerto `DockerVolumes` (`DockerVolumeConnector`) pide el `Mountpoint` real con la **lista de solo lectura** (`GET /volumes/{nombre}`, o `docker volume inspect` por la CLI; también `GET /volumes` para el asistente) y los contenedores que lo montan (los `Mounts` de su `inspect`); el listado y la lectura van por SFTP con el **login SSH del acceso Docker** (o en local para el Docker de este Mac). Con `pause_containers`, los contenedores **en marcha** que lo usan se pausan antes del listado (`POST /containers/{id}/pause`, de la lista de **acciones**, nunca de la del monitor) y se reanudan **siempre**: al terminar la compresión, y otra vez —idempotente— cuando el intento acaba por error, cancelación, tiempo máximo o *panic* (`resume_paused` en `drive`; un *panic* del intento se captura, se reanudan los contenedores y se relanza hacia el ejecutor; un reintento tras un corte de red y, si aun así falla, un aviso «Reanúdalo a mano»). Un contenedor se apunta **antes** de pedir la pausa: si el intento se abandona mientras Docker responde, o la pausa falla por tiempo o por la red (puede haberse hecho), se reanuda igualmente por precaución (sin aviso si no estaba en pausa); un rechazo explícito de Docker no lo pausó y no se reanuda. Cada pausa y reanudación (o su fallo) queda en la actividad como `ContainerActionPerformed` con las acciones nuevas `Pause`/`Unpause` (categoría `containers`), aunque la monitorización esté en `Off`. Restaurar: `ServerFiles` con `access: Docker` (sin resolver ningún contenedor: eso es solo para una BD en un contenedor) en la carpeta del volumen (`DockerVolumeWriter`, el escritor SFTP con el login de Docker) o en una carpeta de este equipo. Requiere permiso de lectura en `/var/lib/docker/volumes` (normalmente `root`).

## 12. Destinos y formato de las versiones

### 12.1 Estructura en cada destino

Todos los destinos (este Mac, un pendrive, un bucket de R2…) guardan las versiones con la misma estructura, así que cada uno se puede leer y reconstruir por separado (ADR-009):

```
~/ArkaBackups/                            ← raíz del destino (p. ej. /Volumes/Backup SSD/Arka o r2://offsite/arka)
├── .arka-repository.json                 ← id del destino, versión de formato, fecha de creación y clave pública de cifrado
├── .arka-keys/identity.age               ← solo si el destino cifra: identidad age protegida con la contraseña
├── web-01/
│   ├── db-shop/
│   │   ├── 2026-11-26_031500.zip
│   │   ├── 2026-11-26_031500.zip.sha256
│   │   ├── 2026-11-26_031500.index.sqlite   ← índice de la versión (§12.3)
│   │   ├── 2026-11-25_031500.zip
│   │   └── …
│   ├── files-var-www/
│   │   ├── 2026-11-26_040000.zip
│   │   └── …
│   └── files-uploads/                    ← tarea en modo incremental (§12.4)
│       ├── 2026-11-26_041500.tree.zst     ← árbol de la versión (la versión en sí)
│       ├── 2026-11-26_041500.tree.zst.sha256
│       └── …
├── .arka/dedup/                          ← repositorio deduplicado, compartido por las tareas incrementales (§12.4)
│   ├── repo.json · key.age · RECOVERY.md · locks/
│   ├── packs/<aa>/<pack-id>.pack
│   └── index/<segmento>.idx
└── crm-db/
    └── db-crm/
        └── …
```

- El staging vive en `~/Library/Caches/Arka/staging/` (macOS) o `%LOCALAPPDATA%\Arka\staging\` (Windows) por defecto, y el repositorio en `~/ArkaBackups` (`%USERPROFILE%\ArkaBackups`). Si el destino principal es otro volumen, se puede poner el staging en ese mismo volumen para que la entrega al principal sea un *rename*; si no, se copia, se comprueba y después se borra.
- Permisos `0700` en la raíz de cada destino de volumen y en el staging (Unix). En Windows no hay modos: las carpetas heredan la ACL de su padre, que en el perfil del usuario ya solo da acceso al usuario, a SYSTEM y a los administradores.
- Un volumen "no conectado" es `/Volumes/<disco>` sin montar en macOS, y una letra de unidad o un recurso compartido (`E:\`, `\\nas\share\`) que no existe en Windows.
- Si el **destino principal** no está disponible (disco desconectado, NAS apagado, credenciales rechazadas), las tareas fallan con `Permanent(DestinationUnavailable)` y su nodo se pinta en rojo con el motivo ("Disco no conectado"). Si lo que falta es una **copia**, solo queda pendiente.
- En un destino cifrado, cada versión es `<nombre>.zip.age` y su `.sha256` es el del fichero cifrado (§16.1).
- Las versiones **incrementales** (§6.3.3) conviven con las zip en la misma raíz: su árbol va en la carpeta de su tarea y sus datos en `.arka/dedup/` (§12.4). En un destino cifrado, todo lo de `.arka/dedup/` salvo `repo.json`, `RECOVERY.md`, `locks/` y `tools/` va cifrado (`.age`).

### 12.2 Contenido del zip

```
2026-11-26_031500.zip
├── manifest.json
├── db/shop.sql                  # versión de BD
├── files/…                      # versión de ficheros: árbol relativo a la raíz elegida
└── .arka/index.sqlite           # índice de la versión (§12.3), siempre la última entrada
```

```json
{
  "format": "arka-backup",
  "format_version": 1,
  "app_version": "0.1.0",
  "run_id": "01936f6e-…",
  "plan": { "id": "…", "name": "shop (MySQL)" },
  "server": { "id": "…", "name": "web-01", "host": "10.0.0.12" },
  "kind": "database",
  "created_at": "2026-11-26T03:15:00Z",
  "source": { "engine": "mysql", "server_version": "8.4.3", "database": "shop",
              "tables": 42, "rows": 1830211, "excluded_data": ["logs"] },
  "compression": { "method": "deflate", "level": 6 },
  "original_size": 1381000000,
  "entries": [{ "path": "db/shop.sql", "size": 1381000000, "crc32": "…" }]
}
```

**Nombres con barra invertida**: en Linux y macOS `\` es un carácter más de un nombre, pero los descompresores y Windows lo leen como separador de carpetas. Un nombre que la lleva se guarda en el zip con `\` como `%5C` (y `%` como `%25`), y esa entrada lleva el comentario `arka:name=percent`, así que un fichero que se llame de verdad `a%5Cb` no se confunde. Arka lo restaura con su nombre real (en Windows, con otro: §10.7); otro descompresor lo extrae como `a%5Cb`. Un nombre que ni así cabe (chocaría con otra entrada) hace **fallar la copia** con `NameNotStorable` y el nombre del fichero: nunca se omite con un aviso. Las versiones incrementales (§12.4) guardan los nombres tal cual, también con `:`.

Con el manifiesto y el `.sha256`, `RebuildCatalog` puede reconstruir el registro de versiones sin la base de datos de la app. El cifrado no aparece en el manifiesto porque se aplica al zip entero al entregarlo; lo describe el `.arka-repository.json` del destino.

---

### 12.3 Índice de la versión (`index.sqlite`)

Cada versión lleva, además del `manifest.json` (un resumen legible a simple vista), un **índice completo en SQLite** con todos los datos de esa copia. Es a la vez un **informe** que se puede consultar y lo que otro Arka necesita para entender y restaurar la versión sin la base de datos original.

- **Dónde**:
  - **dentro del zip**, como última entrada (`.arka/index.sqlite`), porque se completa al terminar la extracción;
  - y **al lado**, como `<versión>.index.sqlite` (o `.index.sqlite.age` si el destino está cifrado), para buscar y explorar sin abrir ni descifrar zips de varios GB.

  Los dos llevan el mismo contenido. El del zip es el de referencia; el de al lado se puede regenerar desde él.
- **Esquema** (versionado con `PRAGMA user_version = 2`; el formato 2 añade las exclusiones de §6.3.2 y el 1 se sigue leyendo; se abre con cualquier visor de SQLite). Las fechas son **segundos Unix (UTC)** en columnas `INTEGER` y las huellas, SHA-256 en **hexadecimal en minúsculas**; `files` tiene la ruta como clave primaria (`WITHOUT ROWID`), lo que da los recorridos por carpeta y los *joins* de la comparación:

```sql
backup(version_id, run_id, created_at, finished_at, kind, "trigger", app_version, format_version,
       compression, encryption, original_bytes, stored_bytes, sha256_of_content, warnings,
       ignored_files, ignored_bytes, ignored_dirs)  -- lo excluido por los .arkaignore (§6.3.2)
host(name, os, os_version, model)                   -- el equipo que hizo la copia
server(id, name, host, group_name, access_kind, server_version, latency_ms)
plan_snapshot(id, name, source_json, schedule_json, retention_json, options_json)
phases(phase, attempt, started_at, finished_at, bytes, items, outcome)
files(path PRIMARY KEY, kind, size, mode, uid, gid, owner, group_name,
      mtime, ctime, btime, atime,                    -- según lo que dé el origen (abajo)
      symlink_target, sha256, crc32, zip_entry, stored_size,
      status, note)                                  -- status: stored | skipped | vanished | unreadable | changed
db_tables("schema", name, kind, engine, collation, "rows", data_bytes, index_bytes, dump_bytes,
          dump_sha256, create_sql)                   -- dump_sha256: huella de la sección de esa tabla en el .sql
db_objects(kind, name, definition_sha256, definer)  -- vistas, rutinas, triggers y eventos
warnings(at, code, path, message)
log(at, level, message)                              -- el log de la ejecución, resumido (≤ 500 líneas)
ignore_files(path, sha256, rules)                    -- los .arkaignore/.gitignore aplicados (§6.3.2)
```

  - `files.path` es relativa a la raíz del origen (`src/app/a.php`; en una versión de BD, el propio `shop.sql`) y `zip_entry` es su entrada (`files/src/app/a.php`, `db/shop.sql`), con el nombre real aunque en el zip vaya codificado (§12.2). Las carpetas se guardan como `kind = dir` y los enlaces simbólicos como `symlink` con estado `skipped`. Un enlace cuyo destino es absoluto o sale de la raíz (`..`) no se guarda (aviso): la versión sigue siendo restaurable en vez de rechazarse entera al abrirla.
  - **Estados**: `stored` (en el zip), `changed` (en el zip, pero su tamaño cambió mientras se leía: `size` es lo copiado), `vanished` (desapareció entre el listado y la copia), `unreadable` (sin permiso o bloqueado) y `skipped` (enlace). Cada estado distinto de `stored` deja además un aviso (`FileChanged`, `FileVanished`, `FileUnreadable`, `ListingSkipped`).
  - `stored_size` es el tamaño comprimido de la entrada, que el escritor del zip conoce en cuanto empieza la siguiente; `backup.stored_bytes` es la suma de las entradas de contenido (el zip sin el manifiesto ni el índice).
  - `sha256_of_content`: en una versión de BD, el SHA-256 del `.sql`; en una de ficheros, el de la lista ordenada `ruta\0sha256\n` de los ficheros guardados (el mismo árbol con el mismo contenido da la misma huella).
  - `phases` recoge las fases **hasta que se cierra el índice** (`Compressing` queda abierta): `Verifying`, `Storing` y `Cataloging` ocurren después y están en el registro de la app.
  - `db_tables` incluye las vistas (`kind = view`, con la huella de su definición en `dump_sha256`); `db_objects.definer` es el `DEFINER` original aunque el volcado lo quite.
- **Escritura**: el pipeline escribe las filas **mientras extrae y comprime**, en lotes de unos miles y en transacciones (nunca guarda `Vec<IndexFile>` del árbol entero): cada fila lleva su SHA-256 al vuelo y el `stored_size` se completa por lotes cuando el escritor del zip conoce el tamaño comprimido. El `manifest.json` también se escribe en streaming (`entries` va a un fichero temporal del staging). Después del manifiesto cierra el índice en el staging, lo añade como última entrada del zip y, en `Storing`, lo entrega al lado **antes** que el zip, con la misma escritura atómica (nombre temporal → *rename*). Un índice que no se puede escribir hace fallar el intento como cualquier error del staging; uno que no se puede entregar al lado solo deja un aviso en el log (se regenera desde el zip). La retención y `DeleteVersion` borran el zip, su `.sha256` y su índice; `Cleanup` borra los índices huérfanos (sin su versión).
- **Lectura** (puerto `VersionIndexReader`, adaptador SQLite de solo lectura): abre el de al lado; si falta, extrae el del zip con un nombre temporal único y lo renombra (**regeneración**); si el destino no se puede escribir, lo deja en la caché privada de índices de la app (`<caché>/index`, `0700`, ficheros `0600`), con un nombre derivado de la **ruta absoluta** del fichero en su destino (dos destinos o dos carpetas con la misma ruta relativa nunca comparten índice, ni colisionan `a/b` y `a_b`). Al primer uso se limpian los temporales y lo que nadie leyó en un mes, y la carpeta se mantiene bajo 2 GiB. Un zip sin `.arka/index.sqlite` es una versión anterior: no tiene índice.
- **Cifrado** (fase 3, §16.1): el de al lado será `<versión>.index.sqlite.age`; el nombre ya lo da `index_sidecar_name(versión, cifrado)`.
- **Fechas de cada fichero**:
  - **local**: `mtime`, `ctime` y **fecha de creación** (`btime` en macOS y Windows; en Linux, si el sistema de ficheros la ofrece);
  - **SFTP**: el protocolo v3 solo da `mtime` y `atime`, así que `ctime` y `btime` quedan vacíos (lo indica el informe);
  - **FTP**: `mtime` (MLSD).
- **Huella por fichero** (`sha256`), calculada al vuelo mientras se comprime y sin releer nada. Permite:
  - **buscar un fichero en todas las versiones** ("¿cuándo cambió `config.php`?");
  - **comparar dos versiones** (ficheros añadidos, modificados y borrados; tablas con más o menos filas o con contenido distinto según `dump_sha256`);
  - verificar ficheros sueltos al restaurar;
  - y es la base de las copias **incrementales deduplicadas** (§12.4): el árbol de una versión incremental es este índice en formato 3.
- **Usos en Arka**:
  - el **informe de la versión** en el Registro (resumen, tablas, árbol de ficheros con sus fechas y permisos, avisos y log), exportable a HTML;
  - el **árbol de selección** de la restauración (§14.9), con fechas y tamaños reales;
  - la **búsqueda** y la **comparación entre versiones**;
  - la **reconstrucción del registro** y el asistente "Recuperar Arka" (§16.2) leen los índices de al lado, sin abrir los zips.
- **Tamaño** (medido con 2 060 entradas de rutas de ~40 caracteres): **~250 bytes por entrada** en el de al lado (la huella en hexadecimal, 64 bytes, y la ruta repetida en `zip_entry` son lo que más ocupa) y **~15 bytes por entrada** comprimido dentro del zip. 1 millón de ficheros ≈ 250 MB al lado y ≈ 15 MB dentro del zip. La base de datos central `arka.db` **no** guarda los ficheros uno a uno: solo el resumen de cada versión.
- **Compatibilidad**: `manifest.json` se mantiene. Una versión sin índice (anterior a esta función) se sigue pudiendo restaurar y explorar a partir del directorio del zip; su informe solo tiene el resumen del registro, la búsqueda la cuenta como "sin índice" y no se puede comparar.
- **Consultas** (§9.3): `GetVersionReport`, `ListVersionFiles`, `SearchFiles`, `CompareVersions` y `ExportVersionReport`; `GetVersionContents` (restauración) usa el índice cuando existe.
- **Formato 3** (ADR-013): añade columnas que admiten `NULL` —`files.chunks BLOB` (los ids de sus fragmentos, `n × 32` bytes), `files.inode`, `files.dev`, `files.reused`, `files.mtime_nsec` y `files.ctime_nsec`— y la tabla `dedup` (§12.4), y `backup.format` (`'zip'` o `'dedup'`). Los nanosegundos son aditivos: un árbol anterior no tiene las columnas y se comparan sus segundos. Los zip nuevos también se escriben en formato 3 (con esas columnas vacías); los lectores siguen aceptando 1 y 2. En una versión incremental el índice **no** va dentro de nada ni al lado: **es** la versión (`<versión>.tree.zst`), y `GetVersionReport`, `ListVersionFiles`, `SearchFiles`, `CompareVersions` y la selección de la restauración lo leen igual (el lector lo descomprime, y lo descifra si hace falta, en la carpeta temporal privada). El informe añade la sección *Deduplicación* (bytes nuevos y reutilizados, ficheros leídos y reutilizados, fragmentos, época). Se pueden comparar una versión zip y una incremental de la misma tarea.

### 12.4 Repositorio deduplicado (copias incrementales)

> RF-66, [ADR-013](adr/0013-copias-incrementales-deduplicadas.md). El formato completo, normativo y pensado para leerse sin Arka, está en [`docs/format/arka-dedup-1.md`](format/arka-dedup-1.md). Aquí, lo que necesita el resto del diseño.

- **Piezas**:

| Pieza | Dónde | Qué es |
|---|---|---|
| `repo.json` | `.arka/dedup/` (en claro, se escribe una vez) | formato (1), `repo_id`, si cifra y los parámetros del troceado y de los paquetes |
| `key.age` | `.arka/dedup/` (solo destinos que cifran) | la clave de deduplicación de cada época, cifrada con la clave pública del destino (§16.1) |
| Fragmento | dentro de un paquete | 512 KiB–8 MiB (FastCDC con tabla *gear* derivada de la clave; un fichero ≤ 512 KiB es un fragmento), comprimido con zstd 3 o tal cual si no ahorra un 3 %; id = `HMAC-SHA256(id_key, contenido)` |
| Paquete | `.arka/dedup/packs/<aa>/<pack-id>.pack[.age]` | ~32 MiB (≤ 64 MiB) de fragmentos con su tabla al final; `pack-id` = SHA-256 del fichero guardado |
| Segmento del índice | `.arka/dedup/index/<fecha>-<uuid>.idx[.age]` | qué fragmentos hay en cada paquete; el índice es la unión de los segmentos |
| Árbol de la versión | `<servidor>/<tarea>/<versión>.tree.zst[.age]` + `.sha256` | el índice de §12.3 (formato 3) comprimido con zstd: la versión |
| Candado | `.arka/dedup/locks/<install-id>.json` | quién escribe o compacta; renovado cada 5 min, caduca a los 30 |
| `RECOVERY.md`, `tools/` | `.arka/dedup/` | cómo recuperar sin Arka y, en volúmenes, `arka-restore` para cada sistema (§16.4) |

- **Escritura atómica** en cada tipo de destino: la de cada objeto es la que ya usan las versiones zip (§11.4, ADR-011 §4): `.partial` → `fsync` → *rename* → `fsync` de la carpeta en volúmenes; temporal → `fsync@openssh.com` si existe → `posix-rename` en SFTP; temporal → `RNFR`/`RNTO` en FTP; `PutObject` o *multipart* en S3; `.partial` → `MOVE` en WebDAV. Y el **orden** hace atómica la versión entera: paquetes → segmento → comprobación de presencia → `.sha256` → **árbol**. Un árbol presente es una versión confirmada; nada lo es antes.
- **Un solo escritor** por repositorio: `DestinationLocks` (este equipo) más el candado del repositorio (otras instalaciones). Ejecuciones, sincronizador, transferencias y compactación lo respetan; la compactación cede el sitio. Las lecturas de este equipo también la excluyen (§10.16, «Nunca bajo una lectura»).
- **Restos de un cierre**: temporales y subidas a medias → `RepositoryObjects::remove_orphans` al abrir el repositorio; paquetes sin segmento → la compactación, pasadas 24 h; fragmentos indexados sin árbol → basura normal de la compactación; árbol confirmado sin catalogar → adopción al arrancar o `RebuildCatalog`.
- **Caché local** (`~/Library/Caches/Arka/dedup/<destino>/`, `%LOCALAPPDATA%\Arka\dedup\<destino>\`, permisos `0700`): `index.sqlite` con los fragmentos (id, paquete, posición, tamaños, época, confirmado, perdido) y sus **recuentos de referencias** por árbol y por tarea, los segmentos ya leídos y los paquetes conocidos; y `trees/<tarea>.sqlite`, el último árbol de cada tarea (para detectar cambios sin descargarlo ni pedir la contraseña). Se pone al día al abrir el repositorio (lista de `index/`, barata), se contrasta con la lista completa de paquetes en la verificación (§10.8) y se reconstruye desde los segmentos si falta (desbloqueado si el destino cifra). Lo escrito por una ejecución queda *sin confirmar* hasta que su segmento está en el destino; al abrir, lo no confirmado se descarta. Se borra al quitar el destino; el árbol de una tarea, al borrarla.
- **Rendimiento esperado**: el troceado y el HMAC corren en hilos bloqueantes (≥ 400 MB/s por núcleo en Apple Silicon; si no, en paralelo por fichero); la memoria está acotada por el canal de lectura (8 MiB), el fragmento en curso (≤ 8 MiB) y los búferes de zstd; el paquete abierto y la cola de subida (4 paquetes por destino) son ficheros del staging (≤ 128 MiB de disco por destino), así que RNF-02 se cumple también aquí. Un árbol ocupa ~80 bytes por fichero comprimido.
- **Pruebas**: §18 (filas *Deduplicación*).

## 13. Persistencia

```sql
-- Escritura
server_groups(id PK, name, name_key UNIQUE, color, icon, position, created_at, updated_at, version)
images(id PK, sha256 UNIQUE, mime, width, height, bytes BLOB, created_at)   -- iconos subidos (PNG 256×256 normalizado); migración 0004
-- servers y server_groups guardan `color` (paleta o `hue:NNN`) e `icon` (`lib:<clave>` o `img:<id>`)
servers(id PK, name UNIQUE, host, group_id NULL REFERENCES server_groups(id), accesses_json, tags_json,
        health, created_at, updated_at, version)
plans(id PK, server_id, name, source_json, schedule_json, retention_json, options_json,
      enabled, repo_subdir UNIQUE, next_fire_at, created_at, updated_at, version)
runs(id PK, plan_id, plan_snapshot_json, trigger, state, attempt, version_id, error_json,
     queued_at, started_at, finished_at)
run_phases(run_id, idx, phase, started_at, finished_at, bytes, items, outcome, PRIMARY KEY(run_id, idx))
versions(id PK, plan_id, server_id, run_id, kind, created_at, file, original_size, stored_size,
         sha256, contents_json, pinned, status, deleted_reason, deleted_at, last_verified_at,
         version)                                    -- concurrencia optimista (migración 0021)
destinations(id PK, name UNIQUE, kind, location_json, encryption_json, status_json, enabled,
             created_at, updated_at, version,                -- sin secretos: solo SecretRef y claves públicas
             quota_json NULL, quota_exceeded)                -- espacio máximo (§6.11.3, migración 0013)
destination_transfers(id PK, from_id, to_id, from_name, to_name, mode, scope_json, retarget_plans,
             remove_source, state, resumable, reason, progress_json, created_at, updated_at,
             finished_at, version)                           -- transferencias (§6.11.2, migración 0013; 0012 reservada)
-- plans.targets_json: los destinos de la tarea (el principal primero); '[]' = solo Este Mac (migración 0010)
version_copies(version_id, destination_id, role, state, key_id, stored_size, sha256, stored_at,
               pending_since, last_verified_at, deleted_reason, deleted_at, error_code, error_message,
               PRIMARY KEY(version_id, destination_id))
activity(id PK AUTOINCREMENT, ts, category, level, server_id, plan_id, run_id, version_id,
         message_key, params_json)                    -- registro de actividad (append-only)
container_inventories(server_id PK, reachability_json, containers_json, observed_at, version)   -- migración 0007
container_groups(id PK, name, name_key UNIQUE, color, icon, position, selectors_json, created_at, updated_at, version)
container_metrics(server_id, container_name, resolution 'm'|'h', bucket, samples, cpu_avg, cpu_max, mem_avg, mem_max,
                  mem_limit, net_rx, net_tx, block_read, block_write, PRIMARY KEY(server_id, container_name, resolution, bucket))
                  -- fase 3: histórico agregado (minutos 24 h, horas 30 días); migración 0011
git_repositories(id PK, server_id → servers ON DELETE CASCADE, access, path, mode, detected_at, pinned, version,
                 UNIQUE(server_id, path))                         -- migración 0008 (§6.14)
git_capabilities(server_id, access, can_exec, git_version, checked_at, PRIMARY KEY(server_id, access))
container_settings(id = 1, paused)                  -- la pausa global de la monitorización
alerts(id PK, kind, severity, subject_kind, subject_id, subject_json, title_key, params_json, first_at, last_at,
       count, state, resolved_at, resolved_by, read_at, version)                   -- centro de notificaciones (§10.10);
       -- migración 0009; UNIQUE(kind, subject_kind, subject_id) WHERE state = 'open'
space_watch(subject_kind, subject_id, enabled, policy_json NULL, paths_json, observed_at, version,
            PRIMARY KEY(subject_kind, subject_id))       -- paths_json: último nivel y medida de cada ruta (histéresis)
outbox(id PK AUTOINCREMENT, event_type, payload_json, created_at, dispatched_at)
settings(key PK, value_json)   -- también server_concurrency, run_log_retention_days, notifications, webhook (solo la
                                --   referencia al llavero y la forma visible), verification y verification_last_pass_at
ui_prefs(key PK, value_json CHECK (json_valid(value_json)), updated_at)   -- preferencias de interfaz (§14.3); migración 0015
-- Copias incrementales y ancho de banda (ADR-013): migración 0020 (las dos partes en una), con lo
-- que el dominio necesita guardar: versions.format y dedup_json, destinations.bandwidth_json y
-- servers.bandwidth_json (los JSON se validan con json_valid). Las columnas de bytes lógicos y nuevos
-- (que en el dominio son original_size y stored_size, también en version_copies.stored_size), los
-- read models y dedup_repositories llegarán con el cableado de la infraestructura.
-- Diseño completo:
--   versions + format ('zip' | 'dedup', por defecto 'zip'), logical_bytes, new_bytes, dedup_json NULL (DedupStats)
--   version_copies + new_bytes (lo que esa entrega añadió al destino)
--   plans.options_json gana format y full_read_every (sin migración: ausentes = zip)
dedup_repositories(destination_id PK → destinations ON DELETE CASCADE, repo_id, encrypted, key_ids_json,
                   created_at, physical_bytes, logical_bytes, garbage_bytes, packs, trees,
                   last_prune_at NULL, last_prune_json NULL, last_pack_check_at NULL, prune_settings_json NULL,
                   version)                         -- lo que se sabe de cada repositorio (la caché grande va aparte)
-- Límite de ancho de banda (ADR-013), en otra migración:
--   destinations + bandwidth_json NULL; servers + bandwidth_json NULL (con apply_to_databases)
--   el límite general va en settings (clave bandwidth)
-- Fuera de arka.db: la caché de cada repositorio deduplicado (índice, recuentos y último árbol de cada
-- tarea) en la carpeta de caché del sistema (§12.4): es grande y se reconstruye desde los destinos.

-- Lectura
rm_servers(…, color, icon, group_color)     -- apariencia propia y color del grupo desnormalizado (§6.13)
rm_server_groups(id PK, name, color, icon, position, updated_at)
rm_schematic_nodes(id PK, kind, parent_id, data_json, state, updated_at)
rm_schematic_edges(id PK, from_id, to_id, plan_id, state, data_json, updated_at)
rm_local_node(...), rm_plan_detail(...), rm_versions(..., copies_json), rm_activity(...)
rm_plan_stats(run_id PK, plan_id, server_id, finished_at, outcome, trigger, duration_ms, phases_json,
              version_id, original_bytes, stored_bytes, warnings)            -- migración 0019: una fila por ejecución terminada
rm_storage_history(destination_id, version_id, plan_id, server_id, bytes, stored_at, deleted_at,
                   PRIMARY KEY(destination_id, version_id))                  -- 0019: cada copia guardada, con su borrado
-- Ambas las refresca el `StatsProjector` desde `runs`, `run_phases`, `versions` y `version_copies` cuando un evento
-- nombra una ejecución o una versión (idempotente; la reconstrucción da las mismas filas).
rm_destinations(id PK, position, versions, used_bytes, pending, failed, last_delivery_at, plans, primary_of, updated_at)
-- (los datos del agregado se leen de `destinations`; rm_destinations solo guarda los recuentos)
-- rm_resources.damaged_versions: versiones corruptas o desaparecidas de la tarea (migración 0006, §10.8)
rm_container_servers(server_id PK, monitoring, via, reachability_json, observed_at, updated_at)
rm_container_map(server_id, container_id, name, project, image, state, health, data_json, last_changed_at,
                 PRIMARY KEY(server_id, container_id))
rm_container_history(id PK AUTOINCREMENT, server_id, container_name, ts, level, message)   -- panel: historial por nombre
-- La pertenencia a grupos NO se guarda en el read model: GetContainerMap la calcula al consultar con el
-- GroupMembershipResolver (puro), así que reordenar un grupo o cambiar una regla no exige reproyectar.
rm_space(subject_kind, subject_id, path, position, total, free, level, next_copy_fits, shortfall_json, reason,
         reason_message, measured_at, observed_at, PRIMARY KEY(subject_kind, subject_id, path))
                                                                                    -- última medida, sin historial (§10.9)
rm_alerts(id PK, kind, severity, subject_kind, subject_id, server_id, plan_id, destination_id, params_json,
          search_text, first_at, last_at, count, state, resolved_at, resolved_by, read_at)
                                                                                    -- abiertas y resueltas de los últimos 90 días
rm_destination_stats(destination_id PK, samples_json, changes_json, deliveries_json, updated_at)
                                                                                    -- velocidad y fiabilidad (§6.11.1); migración 0014
-- destinations.encryption_json (migración 0010) guarda ahora las claves públicas: {recipient, key, previous, enabled_at}
-- rm_versions + format, logical_bytes, new_bytes; rm_destinations + physical_bytes, logical_bytes, garbage_bytes (copias incrementales)
drills(id PK, version_id, plan_id, server_id, version_created_at, trigger, method, outcome, detail, checked, total,
       reduced, findings_json, started_at, finished_at)       -- pruebas de restauración terminadas (§10.11); migración 0018
drill_journal(drill_id PK, version_id, test_json, started_at)  -- pruebas en marcha: la purga del arranque limpia lo que quede
drill_plan_settings(plan_id PK, cadence, every_days, test_mode, test_server_id, updated_at)
                                                               -- los ajustes generales en settings (clave `drill`)
rm_drills(id PK, version_id, plan_id, server_id, plan_name, server_name, version_created_at, trigger, method, outcome,
          reason, checked, total, reduced, findings_json, started_at, finished_at, duration_ms)
projection_offsets(projector PK, last_event_id)
```

- Modo WAL, un único escritor y N lectores; concurrencia optimista mediante `version`.
- `activity` es *append-only*, con una retención configurable (por defecto 1 año).
- Los DTOs de persistencia viven en infraestructura; el dominio no conoce `serde`.

---

## 14. Interfaz gráfica

> **Prioridad máxima del producto.** La animación comunica estado. Cada movimiento responde a una pregunta del usuario: *¿está funcionando?*, *¿se está copiando algo ahora?*, *¿cuánto falta?*, *¿algo va mal?*

### 14.1 Principios

1. **El esquema es la app.** La pantalla principal es el mapa vivo de servidores conectados a este Mac; el resto (tareas, registro, ajustes) son vistas secundarias.
2. **Calma por defecto.** Con todo en orden, la pantalla es casi monocroma, con líneas verdes tenues y latidos lentos. El color intenso y el movimiento rápido se reservan para lo que está pasando ahora o lo que necesita atención.
3. **Datos sin abrir menús.** Cada nodo muestra sus datos clave; un clic abre un panel lateral con todo lo demás.
4. **Moderno y con identidad**: tema oscuro "sala de control" (con tema claro completo), fondo con rejilla de puntos sutil, tipografía variable y cifras monoespaciadas. Nada de *skeuomorfismo* ni de aspecto de plantilla.

### 14.2 Estructura de la ventana

```
╭────────────────────────────────────────────────────────────────────────────────────╮
│ ●●●   ARKA   Esquema  Tareas  Registro  Servidores ▾  Destinos  Restaurar   ⌘K ⚙   │  ← barra superior translúcida
├────────────────────────────────────────────────────────────────────────────────────┤
│  ✓ 11 de 12 tareas al día    ⟳ 1 copiando    ⚠ 1 con error    💾 1,2 TB libres  │  ← KPIs (count-up)
│                                                                                    │
│                         ( E S Q U E M A   —  ver §14.3 )                           │
│                                                                                    │
├────────────────────────────────────────────────────────────────────────────────────┤
│ ⟳ shop · web-01  ▓▓▓▓▓▓▓▓░░░░ 62 %  Comprimiendo  48 MB/s  0:41   │ Próxima: www 1 h │  ← dock de ejecuciones activas
╰────────────────────────────────────────────────────────────────────────────────────╯
```

- **Dónde estoy y cómo vuelvo**: el **logo** (Arka) es un botón "Ir al esquema" que lleva a Esquema desde cualquier pantalla (se resalta al pasar o enfocar con `instant`; la barra a su alrededor sigue siendo zona de arrastre). La marca de sección (fondo y subrayado que se deslizan con `spring.snappy`) también se pone en la **rueda** cuando se está en Ajustes y en la **campana** cuando se está en el centro de notificaciones (`aria-current="page"`). Las pantallas sin pestaña (Ajustes, Notificaciones y los detalles de una tarea o un servidor, §14.4) llevan "**← Volver**" encima del título, que vuelve a la pantalla anterior del historial (o a Esquema —o a la lista, en los detalles— si se llegó directamente), y **Escape** hace lo mismo cuando ningún campo, menú ni diálogo lo usa. Pulsar una pestaña sale como siempre.
- **Barra unificada en macOS** (como Finder o Xcode): la ventana usa `titleBarStyle: Overlay` y los botones de la ventana se colocan con `trafficLightPosition { x: 18, y: 20 }` (`app/tauri.macos.conf.json`), centrados en la altura de la barra (52 px); el logo empieza 16 px después del tercer botón (`titleBarInset()` = 18 + 54 + 16 = 88 px; constantes `TOP_BAR_HEIGHT` y `TRAFFIC_LIGHTS` en `ui/src/lib/platform.ts`, con una prueba que las compara con la configuración). La barra sigue siendo zona de arrastre (`data-tauri-drag-region`). Windows y Linux tienen la barra de título nativa y dejan solo 16 px de margen.
- La **barra superior** lleva la navegación (Esquema, Tareas, Registro, **Servidores ▾**, Destinos y Restaurar) con un indicador que se desliza (*shared layout*), la **campana** del centro de notificaciones (§14.14), la paleta ⌘K y los ajustes.
- **Servidores ▾** agrupa las vistas que trabajan sobre los servidores en un submenú (Radix `DropdownMenu`: se abre con un clic o con Intro, Espacio o ↓; flechas para moverse, Intro para elegir y Escape para cerrar, devolviendo el foco): **Servidores** (la lista), **Git**, **Bases de datos** y **Contenedores**, y tras un separador **Explorador de ficheros…** y **Terminal…**. La entrada aparece activa (con el indicador deslizante y `aria-current="page"`) cuando la vista actual es cualquiera de las cuatro, y en el submenú la vista actual lleva una marca ✓ y el texto "vista actual" para lectores de pantalla. Contenedores solo aparece si algún servidor tiene un acceso Docker, Git si alguno tiene un acceso que pueda tener repositorios (SFTP, FTP o local), y Bases de datos si alguno tiene un acceso MySQL/PostgreSQL, MongoDB o Redis o una tarea copia una base de datos en un contenedor o un fichero SQLite (o si ya se está en esa vista). Las rutas no cambian (`#/servers`, `#/git`, `#/databases`, `#/containers`), así que Atrás y Adelante, ⌘K y los enlaces siguen igual. *Explorador de ficheros…* y *Terminal…* abren un **selector de servidor** (diálogo con el icono de identidad, el nombre y el host de cada servidor; los que no pueden abrirlo aparecen desactivados con el motivo en texto, el mismo de los botones de §14.11 y §14.12); si solo un servidor puede abrirlo, lo abren directamente. Con movimiento reducido, el submenú y el selector solo hacen un *fade* y el chevrón no gira.
- Cada cifra de la **franja de KPIs** es un atajo (un botón con la cifra y su texto en el nombre accesible y lo que abre como descripción; al pasar el ratón se resalta y sube 1 px con `instant`, sin movimiento con movimiento reducido): *tareas al día*, *con error* y *con aviso* abren **Tareas** filtrada por ese estado (los mismos grupos de estados que cuenta la cifra, con un *chip* "Estado: con error" que se quita); *copiando* abre el detalle de la tarea que se está copiando (§14.4; sin copias, Tareas filtrada); *libres en este Mac* abre el panel de *Este Mac* (con sus destinos, §14.3); y *destinos cifrados*, la pantalla **Destinos**.
- El **dock inferior** solo aparece si hay ejecuciones activas o próximas. Muestra cada ejecución con su barra, fase, velocidad, ETA y botón de cancelar; al pasar el ratón, se resalta su línea en el esquema.
- Tamaño mínimo de la ventana: 1100×720. Mientras haya copias activas, el icono de la barra de menús muestra un punto verde fijo (sin animación, §14.15) y un mini-resumen al pulsarlo.

### 14.3 Pantalla principal: el esquema

```
                                                                     ╭────────────────────╮
 ╭─ web-01 ───────────╮      ╭─ [DB] shop · MySQL 8.4 ──────╮        │                    │
 │ ● en línea · 4 ms  │──┬──▶│ 1,38 GB · 42 tablas          │═▶═▶═▶═╗│     ┌────────┐     │
 │ 10.0.0.12          │  │   │ ◔ 62 % comprimiendo · 48 MB/s│       ║│     │  Mac   │     │
 ╰────────────────────╯  │   │ versiones ▮▮▮▮▮▮▯ 6/7        │       ║│     │  mini  │     │
                         │   ╰──────────────────────────────╯       ╠▶     └────────┘     │
                         │   ╭─ [FS] /var/www · SFTP ───────╮       ║│  ◕ 1,2 TB libres   │
                         └──▶│ 3,2 GB · 18.240 ficheros     │───────╢│  148 versiones     │
                             │ ✓ hace 2 h · próxima 04:00   │       ║│  ⟳ 1 activa        │
                             │ versiones ▮▮▮▮▮▮▮ 7/7        │       ║╰────────────────────╯
                             ╰──────────────────────────────╯       ║        ESTE MAC
 ╭─ crm-db ───────────╮      ╭─ [DB] crm · PostgreSQL ──────╮       ║
 │ ✕ sin conexión     │─────▶│ ✕ falló hace 20 min          │─ ✕ ─ ─╢
 ╰────────────────────╯      ╰──────────────────────────────╯       ║
 ╭─ legacy ───────────╮                                             ║
 │ ○ desactivado      │┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈┈╜
 ╰────────────────────╯
```

**Disposición (layout)**

- El nodo **Este Mac** es el **hub**, grande y centrado verticalmente: anclado a la derecha o, si hay destinos además de *Este Mac*, en la tercera columna, con los destinos a su derecha. Muestra la silueta del modelo detectado (Mac mini, MacBook o iMac) y el **nombre real del equipo**.
- Con más de 12 servidores o 24 recursos se reserva espacio para un índice de tareas al alejar la cámara (<42 %). Busca por servidor o recurso, muestra las operaciones activas y errores primero y permite acercarse al nodo visible que representa la tarea, incluso si está agrupada. El ajuste admite hasta 1 % y respeta el dock. La navegación del índice no modifica la disposición guardada. Al señalar una fila se ilumina su ruta. En la vista alejada el canvas de partículas usa un píxel por píxel CSS y un núcleo de al menos 1,5 px para evitar puntos subpíxel, manteniendo el texto y las conexiones vectoriales a resolución nativa.
- En el modo **Convergente** (por defecto), los servidores van en la columna izquierda, sus recursos en la columna central y todas las líneas convergen hacia el Mac con curvas Bézier suaves, como un embudo. Se calcula con ELK (`layered`, de izquierda a derecha).
- En el modo **Radial** (conmutador en la esquina), el Mac queda en el centro con los servidores en círculo y los recursos como satélites de su servidor. Es ideal para pocos servidores y para modo presentación.
  - **Implementado (#17)**: conmutador **Convergente | Radial** al principio de la barra de controles (abajo a la izquierda), recordado por usuario en `ui_prefs` (clave `schematic.mode`, `{"version":1,"mode":"radial"}`). Al cambiar, cada nodo se desliza a su sitio en el otro modo (`spring.soft`, escalonado, como "Restablecer") mientras la cámara encuadra el destino (o el encuadre guardado de ese modo); con movimiento reducido, *fade* de 120 ms y encuadre inmediato.
  - **Disposición** (`features/schematic/model/radialLayout.ts`, pura y probada): el Mac en el origen; el anillo es una elipse algo aplanada (`ASPECT` 0,7: las pantallas son más anchas que altas) que se lee desde arriba en sentido antihorario, en el orden de la columna de Convergente (grupos en su orden, "Sin grupo" al final, y el "+" al final). Todas las líneas salen del anillo interior: los **satélites** de un servidor con varias tareas (el servidor va justo detrás, en la misma dirección) o el propio servidor (una tarea o plegado), un grupo plegado y el "+". Cada unidad recibe el ángulo que necesita (la extensión tangencial de sus tarjetas en ese ángulo) más un reparto igual del sobrante; un grupo necesita además sitio para su etiqueta. El radio crece hasta que nada se solapa (probado de 1 a 30 servidores, con y sin grupos y destinos) y añadir un servidor solo reparte el anillo una vez más: el orden se mantiene y cada servidor gira menos de una porción.
  - **Destinos**: un arco a la derecha del Mac, enfrente de los servidores (que ocupan el resto del anillo, centrados a la izquierda); sin destinos, los servidores dan la vuelta completa.
  - **Grupos**: un **sector anular** detrás de sus miembros, con el color del grupo (borde fino y relleno tenue; "Sin grupo" discontinuo y sin color), que se ajusta a donde estén sus miembros (también mientras se arrastra uno), con una etiqueta en forma de pestaña sobre el centro de su arco exterior (icono, nombre, estado con icono y texto, plegar y menú). El sector no recibe el puntero; la etiqueta sí. En Radial no se reordenan grupos ni se mueve un servidor de grupo arrastrando (no hay columna): eso se hace en Convergente o en Servidores.
  - **Líneas**: los mismos componentes que Convergente (estados, tonalidades, partículas, candados, insignias); en Radial son radios rectos del borde de cada nodo al borde del Mac (`spokeCurve`), así que el punto medio (corte ✕, insignia) sigue en t = 0,5.
  - **Teclado**: ←/→ siguen las conexiones; ↑/↓ recorren el anillo (el anterior o siguiente alrededor del Mac). Plegados, zoom semántico, estado vacío y minimapa como en Convergente.
- Hay zoom, *pan* y minimapa.
- **Disposición personal** (RF-62): el esquema se queda **como lo deja el usuario**.
  - **Qué se guarda**: la posición de cada nodo que se arrastra (servidores, recursos, *Este Mac* y destinos), también **dentro de los grupos** (posición relativa a su contenedor, que crece para abarcarlos), la posición de cada **grupo** (arrastrándolo por una zona vacía del contenedor; reordenar sigue siendo arrastrar la cabecera por su asa), los grupos y servidores plegados, los grupos ocultos por los *chips* y el **encuadre** (zoom y desplazamiento).
  - **Dónde**: en la base de datos de la app (preferencias de interfaz `ui_prefs`, consulta `GetUiPreferences` y comando `SetUiPreferences`, con escritura agrupada cada 500 ms), no en el almacenamiento del navegador: sobrevive a reinicios y a limpiezas de la caché de la vista web. Va en el modo **Convergente** y en el **Radial** por separado.
  - **Lo nuevo no desordena lo tuyo**: un servidor, recurso o destino nuevo se coloca donde diga el *layout* automático, empujando solo lo imprescindible para no solaparse; uno borrado libera su sitio. Si una posición guardada deja de ser válida (por ejemplo, el nodo cambió de grupo), se usa la calculada.
  - **Botón "Restablecer"**: aparece en la barra de controles **solo cuando la disposición se ha tocado** (entra con `quick`), con un punto que indica "personalizado". Al pulsarlo, todos los nodos vuelven a la disposición calculada con la transición animada (`spring.soft`, escalonada) y el encuadre se ajusta a la vista; un aviso "Disposición restablecida · **Deshacer**" permite volver a la tuya durante 10 s. Su menú ofrece también "Restablecer solo el encuadre" y "Restablecer solo este grupo".
  - Con movimiento reducido, los nodos cambian de sitio con un *fade* de 120 ms.
  - **Pruebas**: guardar y recuperar la disposición (también dentro de grupos y en los dos modos), un nodo nuevo que no mueve los guardados, el botón que solo aparece con cambios, restablecer y deshacer.
  - **Implementado**: un documento JSON por modo en `ui_prefs` (migración `0015`, claves `schematic.layout.convergent` y `schematic.layout.radial`) con las posiciones arrastradas (`positions`: absolutas o, dentro de un grupo, relativas a su contenedor con la clave del grupo), las de los grupos (`groups`), los servidores y grupos plegados, los grupos ocultos por los *chips* y el encuadre (`viewport`). Arka no lo interpreta: la aplicación comprueba la clave (`a-z0-9._-`, hasta 64), el tamaño (256 KB) y que sea un objeto JSON, y el almacén que sea JSON válido. La UI (`features/schematic/model/personalLayout.ts`, puro y probado) lo valida al leerlo (una entrada rota no tira las demás) y lo combina con el *layout* de ELK (`mergeLayout`): lo guardado queda fijo; lo demás sale del *layout* automático y, si choca con algo, se empuja lo justo (hacia abajo; el Mac y los destinos, hacia la derecha), con los recursos siguiendo a su servidor empujado y los destinos al Mac movido; un miembro nunca queda sobre la cabecera y su contenedor crece para abarcarlo; una posición de otro grupo o de un nodo que ya no está se ignora, y al escribir se olvidan las de servidores, tareas, destinos y grupos borrados. Arrastrar un servidor a otro grupo sigue moviéndolo de grupo; soltarlo en el suyo (o fuera de todos) guarda su sitio. El área vacía de un contenedor lo mueve con sus miembros; el asa de la cabecera sigue reordenando. "Personalizado" = hay alguna posición o grupo movido (el encuadre solo no cuenta). "Restablecer" sustituye al antiguo "Reorganizar"; "Restablecer solo este grupo" está en su menú (y en el de "Restablecer", uno por grupo movido). El encuadre se guarda solo cuando lo cambia el usuario (rueda, arrastre o los botones de zoom), nunca por un ajuste automático. Escritura agrupada (500 ms) y forzada al ocultar la página. La primera vez se importa lo que guardaba el navegador (`arka.schematic.positions`, `.collapsed`, `.groups.collapsed` y `.groups.hidden`) y se borra. En **Radial** las posiciones guardadas son absolutas y llevan la clave del grupo del nodo (`group`): sirven para "Restablecer solo este grupo" y se ignoran si el nodo cambió de grupo; lo no movido se empuja hacia fuera, alejándose del Mac (`mergeRadialLayout`). Un modo que se usa por primera vez hereda los plegados y los grupos ocultos del otro, nunca sus posiciones ni su encuadre. Los dos documentos y el modo elegido se leen a la vez al abrir el esquema, así que cambiar de modo es instantáneo.

**Expansión servidor → recursos**

- Si un servidor tiene **más de una tarea** (por ejemplo una BD y ficheros), el esquema **se abre en ramas**: el nodo del servidor se conecta a un nodo por recurso (🛢 BD, 📁 Ficheros) y **cada recurso tiene su propia línea hasta el Mac**.
- Si tiene **una sola tarea**, el recurso se muestra integrado en el propio nodo del servidor (sin rama intermedia), con una única línea al Mac.
- El usuario puede **plegar** un servidor; en ese caso se ve una única línea agregada cuyo estado es el más relevante de sus recursos (prioridad: copiando > error > sin conexión > aviso > pendiente > al día > desactivada) y un contador "2 recursos".
- **Animación de apertura**: los nodos hijos emergen desde el nodo padre con *spring* (`spring.soft`), escalonados 40 ms, mientras las líneas se dibujan de origen a destino (`pathLength` 0 → 1). El cierre es la animación inversa.

**Color de identidad y tonalidad de estado** (§6.13)

Cada línea se pinta con el **color de identidad** de su servidor: el suyo; si no tiene, el de su grupo; si tampoco, el acento de la app. El **estado** no cambia el tono (el color sigue diciendo *de quién* es la línea): se expresa con la **tonalidad** (luminosidad y saturación en OKLCH), el **grosor**, el **patrón**, el **movimiento** y una **insignia** en el centro de la línea. Así, con 30 servidores de colores distintos, sigue viéndose de un vistazo cuál está pasando datos y cuál tiene un problema.

- **El gris queda reservado a lo desactivado**: ningún otro estado usa gris, para que "desactivado" se distinga al instante.
- **El rojo y el ámbar de estado** solo aparecen en las **insignias** (✕ y ⚠), nunca como color de una línea. La paleta de identidad excluye los tonos que se confundirían con ellos (§14.5).
- Las tonalidades se derivan del color base con funciones puras (`identityTones(base) → { vivid, glow, base, muted, faint }`), con contraste AA garantizado sobre el fondo en los dos temas. Implementado en `ui/src/design-system/identity.ts`: luminosidad y croma fijos por tonalidad y tema, croma recortada a sRGB y luminosidad corregida hasta cumplir el contraste frente a `--bg-0` y `--bg-2`: `vivid` ≥ 4,5:1 (también pinta la etiqueta "62 % · 48 MB/s"), `base`, `muted` y `faint` ≥ 3:1 (AA de elementos gráficos). Además `tint`, `halo` e `ink` (texto sobre `base`) para nodos, contenedores y avatares.
- Los nodos de servidor y recurso, los contenedores de grupo, el minimapa, las tarjetas de Servidores, las secciones y chips de grupo, Tareas y el Registro muestran el **icono o la imagen en un círculo del color de identidad**; los problemas llevan una insignia en la esquina del círculo (✕ roja, ⚠ ámbar, ⦸ sin conexión), así se leen de un vistazo entre muchos colores.
- **Aviso**: la línea queda estática en tono apagado y es la insignia ⚠ la que late (`warnBlink`). **Sin conexión**: el nodo se atenúa con `saturate(0.4)` sin perder su color.

| Estado | Condición | Línea (en el color de identidad) | Animación e insignia |
|---|---|---|---|
| **Copiando** | Ejecución en curso | Tono **vivo** (máxima luminosidad y saturación), 3 px, con *glow* del mismo color | **Partículas hacia el Mac** en tono vivo; la velocidad es proporcional a MB/s y la densidad, al tamaño. Etiqueta "62 % · 48 MB/s". En `Compressing`, las partículas se acumulan en el extremo del Mac en un pequeño "embudo" que pulsa |
| **Restaurando** | Un trabajo de restauración escribe en este recurso | Tono **vivo**, 3 px, con *glow* | Partículas **al revés, del Mac al servidor**, e insignia ⟲ con "Restaurando 41 % · 30 MB/s". Tiene prioridad sobre todos los demás estados |
| **Activa y al día** | Habilitada, última copia correcta y servidor en línea | Tono **base**, 2 px | Trazo estable, sin simular tráfico |
| **Pendiente** | Habilitada y aún sin copias, o próxima ejecución en menos de 5 min | Tono **base**, discontinua | Guiones fijos hasta que empieza la copia |
| **Aviso** | Reintentando, versión con avisos, cuota excedida, versiones corruptas o desaparecidas (verificación, §10.8) o copia más antigua de lo esperado | Tono **apagado**, 2 px | Insignia **⚠ ámbar** en el centro, que late despacio (cada 2 s) |
| **Error** | Última ejecución fallida | Tono **apagado**, **cortada** en el centro | Insignia **✕ roja** en el corte; una sacudida única al entrar en el estado y después estática |
| **Sin conexión** | `HealthProbe` dice `Offline` | Tono **tenue** (muy baja luminosidad), discontinua larga | Insignia ⦸ "sin conexión desde 10:42"; el nodo del servidor conserva su color pero muy atenuado |
| **Desactivada** | `enabled = false` | **Gris punteada** (`--line-off`), el único estado gris | Ninguna; el nodo del recurso se muestra al 50 % de opacidad y en escala de grises |

Las transiciones entre estados son un *crossfade* de 400 ms entre tonalidades del mismo color; al pasar de Copiando a Al día, las últimas partículas "llegan" al Mac antes de desaparecer, sin cortes bruscos. Al plegar un grupo, la línea agregada usa el color del grupo. Con movimiento reducido no hay partículas ni latidos: Copiando se dibuja en tono vivo con un rayado estático, y las insignias siguen visibles.

**Contenido de los nodos**

- **Servidor**: nombre, host, punto de salud con latido si está en línea, latencia, iconos de los accesos (MySQL, SFTP…) e interruptor rápido para activar o desactivar todas sus tareas. Si tiene acceso Docker, una insignia **🐳 11/12** (en marcha / total, del último inventario conocido; ámbar o roja si hay contenedores con problemas y gris si la monitorización está desactivada). Un clic en la insignia abre la pestaña Contenedores centrada en ese servidor. La insignia **no abre conexiones**: usa el read model.
  - **Espacio** (§10.9): solo si está en `Low` o `Critical`, una insignia de disco en ámbar o rojo con el peor caso ("💽 4 % libre · /var"); con todo bien no se dibuja nada (calma por defecto). Su panel tiene una sección **Espacio** con una barra por ruta medida (usado y libre, con el umbral marcado), la fecha de la medida, "Comprobar ahora" y, si no se puede medir, el motivo.
- **Recurso BD**: icono del motor y versión; nombre de la BD; tamaño actual y número de tablas; última copia (hace X, con ✓ o ✕); próxima ejecución; Mientras copia, un **anillo de progreso** rodea el icono, aparece la fase actual y una barra interpolada. Las versiones guardadas y el espacio ocupado en el Mac se ven en el panel del recurso, no en el nodo.
- **Recurso Ficheros**: ruta, acceso, nº de ficheros y tamaño; el resto igual que en BD.
- **Este Mac**: nombre del equipo; volumen del repositorio con una **barra de ocupación** y cifras de espacio libre, total y usado por Arka; nº total de versiones y tamaño; nº de copias activas. Al terminar una copia con éxito, el nodo emite una **onda verde** (`celebrate`) y el contador de versiones hace *count-up*.

**Grupos de servidores** (§6.10)

- Cada grupo es un **contenedor** en la columna de servidores: un área redondeada con borde fino del color del grupo y un fondo apenas tintado. Su **cabecera** muestra un punto de color, el nombre, "4 servidores · 7 tareas", el **estado agregado** (con la misma prioridad que al plegar un servidor) y las acciones (Copiar todo ahora, Activar/Desactivar, Renombrar, Color y Borrar).
- Los servidores sin grupo van en un contenedor final **"Sin grupo"**, sin color. Si no existe ningún grupo, no se dibujan contenedores y el esquema se ve como siempre.
- **Plegar un grupo** lo convierte en un único nodo compacto (nombre, recuento y mini-indicadores de estado) con **una sola línea agregada** hasta el Mac. Si alguna tarea del grupo está copiando, esa línea lleva el flujo de partículas, con la suma del throughput de sus copias. Desplegar hace emerger los servidores con `spring.soft` y escalonado, y redibuja sus líneas con `draw`. El estado plegado o desplegado se guarda por grupo.
- **Arrastrar un servidor** a otro contenedor lo mueve de grupo (`MoveServerToGroup`): mientras se arrastra, el contenedor destino se ilumina con su color y, al soltar, el layout se recoloca con una transición animada. Los grupos se reordenan arrastrando su cabecera.
- El layout usa **nodos compuestos de ELK** (grupo → servidores → recursos), manteniendo el flujo izquierda → derecha hacia el Mac.
- Encima del lienzo hay una barra de **chips de grupo** para mostrar solo algunos grupos (filtro de vista; no cambia datos). ⌘K incluye "Ir al grupo…", "Copiar grupo… ahora" y "Nuevo grupo".
- Los colores son la paleta de identidad `--identity-1` … `--identity-12` o un tono libre (§6.10.1, §14.5), compartida con los grupos de contenedores y sin rojos ni ámbares de estado. El contenedor se tiñe con `tint` y su borde con `base`; la cabecera muestra el icono del grupo en su círculo. Al plegarlo, la línea agregada usa el color del grupo.

**Destinos** (§6.11)

- Si solo existe el destino *Este Mac*, se dibuja dentro del nodo del Mac y el esquema no cambia. En cuanto hay otro destino, aparece una **cuarta columna** a la derecha del Mac con un nodo por destino, en el orden de la pantalla Destinos. El Mac sigue siendo el hub.
- **Nodo de destino**: icono de su tipo (silueta del Mac, `hard-drive` para un disco externo, `usb` para un pendrive, `server` con el rótulo "NAS", servidor con flecha para SFTP y FTP, `globe` para WebDAV y `cloud` con el nombre del proveedor), nombre, 🔒 si cifra (🔓 en FTP sin TLS), anillo de espacio o de cuota (ámbar en `Low`, rojo en `Critical`, con el texto "quedan 1,4 GB · la próxima copia no cabe" si es el caso), número de versiones y tamaño, "última entrega hace X" y, si las hay, "3 copias pendientes". Un clic abre su panel: estado, espacio por tarea, cifrado y las acciones Probar, Entregar ahora y Expulsar.
- **Líneas Mac → destino**: una por destino, con el estado más relevante de sus copias y la **misma tabla y prioridad** que las líneas recurso → Mac: *Copiando* mientras entrega (partículas con la velocidad de la subida), *Al día*, *Pendiente* (hay copias esperando y el destino está conectado), *Aviso* (poco espacio, cuota cerca del límite, la próxima copia no cabe o copia que se reintenta), *Error* (credenciales rechazadas, FAT32 con más de 4 GB, huella SSH cambiada), *Sin conexión* (pendrive o disco desenchufado, NAS o servidor inaccesible; el nodo se desatura con "desconectado desde el martes · 3 pendientes") y *Desactivada*.
- **Copias incrementales** (ADR-013 punto 11), sin estados ni animaciones nuevas: las partículas servidor → Mac son lo **leído** del servidor y las de Mac → destino lo **subido**, así que una copia incremental casi sin cambios apenas mueve partículas (es exactamente lo que pasa); la densidad sigue la velocidad real. La etiqueta de *Copiando* dice "12 % · 4 MB/s · 98 % sin cambios". Una **compactación** pone la línea Mac → destino en *Copiando* solo si rehace paquetes (partículas de lo que sube) y en el dock como un trabajo con su progreso; borrar paquetes no mueve nada. El anillo del nodo de un destino con repositorio deduplicado es su espacio **físico**; el *tooltip* añade "guarda 4,1 TB de versiones · ahorro ×13 · 3,2 GB pendientes de compactar".
- **Límite de ancho de banda** (§10.17): una línea frenada por un límite añade al *tooltip* "limitada a 2 MB/s (horario de oficina)" y, en el dock, un icono `gauge` junto a la velocidad. Las partículas siguen la velocidad real, así que se ven más lentas sin ningún efecto añadido.
- **Principal y copias**: al pasar el ratón por un recurso se resaltan sus destinos; la línea del principal es continua y la de cada copia lleva una pequeña etiqueta "copia".
- **Enchufar y desenchufar**: al montar un volumen conocido, su nodo entra desde el borde derecho (`spring.soft`) y la línea se dibuja (`draw`); si tiene copias pendientes, empiezan las partículas. Un volumen que Arka aún no conoce aparece como nodo fantasma "¿Usar *KINGSTON* como destino?", que abre el asistente. Al desmontarlo, la línea pasa a *Sin conexión* con `stateCrossfade` y el nodo se queda en su sitio.
- **Panel de *Este Mac***: además del repositorio local, una sección **Destinos** lista todos los destinos (*Este Mac* el primero) con el icono de su tipo, el estado de conexión, el anillo de espacio (o de lo ocupado frente a su espacio máximo), versiones y tamaño, copias pendientes y las tareas que lo usan como principal o como copia; cada uno abre su panel y "Ver todos los destinos" lleva a la pantalla Destinos. Así una copia a un disco externo se ve también desde el Mac. Lee `ListDestinations` y `ListPlans` (sus `targets`; una tarea sin destinos guarda en *Este Mac*).
- **Destinos fuera de la vista**: el encuadre guardado (§14.3 "Disposición personal") puede dejar la cuarta columna fuera del lienzo (por ejemplo, si se guardó antes de que existiera el destino). Tras el primer encuadre y tras cada movimiento, si algún nodo de destino queda entero fuera, un aviso arriba a la derecha dice "N destinos fuera de la vista" con **Mostrar**, que encuadra todo (y guarda ese encuadre). No se mueve el encuadre del usuario sin que lo pida. Entra con `quick` (con movimiento reducido, *fade*).
- **Movimiento reducido**: *fades* de 120 ms, sin deslizamiento ni partículas; el estado siempre lleva icono y texto.

**Seguridad a la vista: candados**

La seguridad se ve en el esquema sin abrir ningún menú, con dos ideas distintas y bien diferenciadas:

- **En tránsito** (servidor → Mac): ¿la conexión va cifrada?
- **En reposo** (Mac → destino, y las versiones): ¿las copias guardadas están cifradas?

| Dónde | Cifrado | Sin cifrar |
|---|---|---|
| **Línea servidor → Mac** (en tránsito: SFTP, túnel SSH, MySQL/PostgreSQL/MongoDB con TLS y FTPS) | **Verificada**: un **candado cerrado** pequeño en el tono base de la línea, junto al nodo del servidor (al inicio de la línea): SSH con huella confirmada, túnel SSH, FTPS (CA pública o certificado fijado), una BD con `VerifyIdentity` o con su certificado fijado (TOFU, §16). Al pasar el ratón: "Conexión cifrada · SSH (SFTP)", "· Túnel SSH", "· TLS", "· FTPS (TLS)" o "· TLS si el servidor lo ofrece". **Sin verificar**: un **candado cerrado neutro con un aro ámbar** (BD con TLS `Required` sin certificado confirmado): "Conexión cifrada sin verificar el servidor" y cómo verificarla (probar el acceso y confirmar la huella) | **Candado abierto** con un punto ámbar (FTP sin TLS, una BD con TLS desactivado, Redis por red y una BD con `Preferred` sin certificado confirmado, que puede volver a texto plano). Tooltip: "Los datos viajan sin cifrar por la red" (o "pueden viajar sin cifrar") y cómo protegerla. Lo calcula el dominio (`Access::transit` → `TransitChannel` y `Access::transit_security` → `TransitSecurity`: `Verified`, `Unverified` u `Open`) y llega en `ResourceNodeDto.transit` (`security`); una línea plegada con varios recursos muestra el más débil |
| **Nodo de un destino** (en reposo) | **Insignia de candado cerrado** en la esquina del nodo, con un aro sutil del color del destino, y el texto "Cifrado · clave ab12…" en el panel | Sin insignia en *Este Mac*. En pendrive, disco externo, NAS o nube, un **candado abierto gris** discreto (se puede ocultar) |
| **Línea Mac → destino** mientras entrega | Las partículas salen del Mac como puntos y, al cruzar un **anillo de cifrado** junto al nodo del Mac, se convierten en **cápsulas selladas** (rectángulos redondeados con un brillo), que llegan así al destino | Partículas normales (puntos) |
| **Línea Mac → destino** en reposo | Un candado cerrado diminuto en el centro de la línea | — |
| **Versiones** (Registro, línea temporal del panel, informe) | Icono de candado junto al tamaño, y "Cifrada (age)" en el informe | — |
| **Restaurar desde un destino cifrado** | El asistente muestra el candado cerrado del destino. Con la contraseña correcta, el arco del candado **se abre** (300 ms) y aparece "Desbloqueado para esta restauración". Con la contraseña incorrecta, una sacudida (`alarm`) | — |
| **Asistente de cifrado** (destinos) | Al activar el cifrado, el candado del resumen **se cierra** con un *clic* visual y un pequeño destello. La hoja de recuperación muestra el mismo candado | — |
| **Cabecera de la app** | Un resumen opcional en los KPIs: "🔒 4 de 5 destinos cifrados" | — |

- **Iconos**: `lucide` `lock`, `lock-open`, `shield-check` y `key-round`, con el mismo trazo que el resto. El candado nunca usa los colores de estado (rojo o ámbar) salvo el punto ámbar de "en tránsito sin cifrar".
- **Movimiento reducido**: no hay transformación de partículas (la línea muestra solo el candado) ni animación de apertura (cambio de icono instantáneo).
- **Accesibilidad**: cada candado tiene `aria-label` ("Conexión cifrada", "Destino cifrado", "Copia sin cifrar") y nunca es el único indicador: el panel lo dice con texto.

**Interacción**

- Al **pasar el ratón por una línea o un recurso** se resalta la ruta completa (servidor → recurso → Mac → destinos de esa tarea) y el resto se atenúa al 30 %. Aparece un tooltip con la última copia, la próxima y la retención.
- Un **clic en un recurso** abre un panel lateral (*shared layout*: el nodo "crece" hacia el panel) con:
  - **datos**: para BD, tablas con su tamaño en un *treemap* animado; para ficheros, desglose por tipo y carpetas;
  - **línea temporal de versiones**: un punto por versión, protegidas con 📌, borradas como fantasmas; al pasar el ratón se ve el tamaño y la duración;
  - **acciones**: Copiar ahora · Pausar/Activar · Editar · Ver registro · Mostrar en Finder · Restaurar.
- Un **clic en un servidor** (o en la parte del servidor de un nodo con una sola tarea, o Intro sobre un servidor con varias) abre el **panel del servidor**: estado (salud, latencia, última comprobación, tareas con error), **accesos con su candado** de tránsito (el mismo criterio que `Access::transit`), sus **tareas** (cada una abre su panel) y lo que aportan las *features* por **ranuras** (`ui/src/features/schematic/components/panel/server/slots.ts`): secciones tras "Tareas" (p. ej. *Repositorios*, Git) y botones del pie ("Explorar ficheros", "Abrir terminal", "Restaurar a un momento…"). Un botón que no aplica al servidor aparece deshabilitado con el motivo. Plegar y desplegar tiene su propio botón (el chevrón).
- Un **clic en el Mac** abre el resumen del repositorio: espacio por servidor (un *sunburst*), versiones totales y cambio de ubicación.
  - **Implementado**: el *sunburst* (anillo interior = servidores, exterior = sus tareas, con el color de identidad de cada servidor en tono `base` y `muted`) sale de `GetStorageGrowth` y tiene un selector de destino (*Este Mac* y los demás). Debajo, el **crecimiento** del destino (30 días, 90 días o 1 año): área de lo usado por Arka, proyección discontinua hasta la capacidad y la frase de la previsión («Al ritmo actual, el disco se llena en ~4 meses», «El espacio usado no crece», «Aún no hay historial suficiente para estimar») con el libre y el total. Los segmentos entran con `spring.soft` escalonado y las líneas con `draw`; con movimiento reducido, *fades* de 120 ms. Cada gráfico es una imagen con su resumen en `aria-label`, los segmentos se recorren con el teclado y «Ver como tabla» muestra los mismos datos en una tabla. Sin `recharts` (ADR-002): SVG propio, para usar los *presets* de movimiento y los tokens, y no añadir una dependencia de ~100 KB por tres gráficos.
  - En el **panel de un recurso**, la sección **Historial** (`GetPlanStats`): periodo (30 días, 90 días o 1 año), cifras (copias, tasa de éxito, duración media, ahorro de compresión y velocidad media), tamaño de cada copia (original y comprimido), duración de cada ejecución (las fallidas llevan «×» y las canceladas «–», además del color) y tiempo medio por fase.
- Un **clic derecho** en cualquier nodo abre el menú contextual con las mismas acciones.
- Para **añadir un servidor** hay un nodo fantasma "+" al final de la columna de servidores, que abre el asistente.
- Con el esquema vacío (primer uso), solo se ve el Mac con un halo y una animación invitando a "Conecta tu primer servidor".

### 14.4 Otras pantallas

- **Tareas**: tabla y tarjetas de todas las tareas, con estado, programación, retención y última copia. El **asistente de nueva tarea** es un *stepper* con transición direccional:
  1. *Servidor*: elegir uno o crearlo en el momento.
  2. *Recurso*: BD (explorador de tablas con tamaños y *checkboxes* jerárquicos) o Ficheros (explorador remoto y *globs* con vista previa del nº de ficheros incluidos).
  3. *Programación*: selector visual y próximas 5 ejecuciones en vivo.
  4. *Retención*: presets y editor, con la **previsualización en la línea temporal de 90 días** (§7.3) y el espacio estimado.
  5. *Destinos*: el principal (por defecto *Este Mac*) y las copias, cada una con su retención o "la de la tarea", con un aviso si ninguna copia queda fuera de este Mac.
  6. *Opciones*: compresión (deslizador velocidad ↔ tamaño), reintentos y timeouts. El cifrado lo decide cada destino. En una tarea de **ficheros**, primero el **modo de copia** (§6.3.3), como dos tarjetas seleccionables con icono y texto:
     - *Copia completa (zip)*: "Cada copia es un zip independiente que se abre con cualquier programa. Cada copia lee y guarda todo el origen".
     - *Incremental deduplicada*: "Solo se lee del servidor y se guarda lo que ha cambiado. Cada versión sigue siendo completa al restaurar. Para abrirla sin Arka hace falta la herramienta gratuita `arka-restore`".
     
     Si el origen supera 5 GB o 10 000 ficheros (de la vista previa del paso *Recurso*), la incremental lleva la etiqueta "Recomendada para este origen" y una estimación ("Con 30 versiones: ~210 GB en zip, ~9 GB incremental", con la tasa de cambio supuesta del 1 % diario y la indicación de que es aproximada). Con el modo incremental, la compresión desaparece y, en *Avanzado*, "Leer todos los ficheros cada N días" (30). Con una BD, el modo no se muestra.

     *Implementado* (issue #39): el modo va en el paso *Opciones* como un `radiogroup` de dos tarjetas (`ModePicker`, `ui/src/features/incremental`), con la incremental **nunca** preseleccionada: solo lleva la etiqueta y la estimación (zip = 30 × la versión comprimida; incremental = la primera copia con zstd + 29 × un 1 % de ella). "Leer todos los ficheros cada N días" (1–365, 30 por defecto) va bajo las tarjetas, no en un *Avanzado*; la compresión del zip se sustituye por una nota. Con el modo incremental, la previsualización de la retención estima cada versión con lo que cambia (1 % del origen). Al **editar** una tarea, si el modo elegido difiere del actual, una nota dice que solo afecta a las copias siguientes (y que la próxima incremental leerá todo una vez, o que la próxima será un zip completo). La interfaz solo envía el modo en tareas de ficheros y `fullReadEveryDays` solo con el incremental (`UpdatePlan` sin modo conserva el actual). El *Resumen* muestra la fila *Modo*.
  7. *Resumen*: mini-esquema animado servidor → recurso → Mac → destinos y botón "Crear y copiar ahora".
  - **Teclado y accesibilidad**: cada paso es un formulario (Intro avanza; los botones secundarios no envían), su título recibe el foco al cambiar de paso y una región `aria-live` anuncia «Paso N de M: …». Al intentar seguir con errores, el pie muestra **todos** los problemas del paso (no solo el primero), cada uno en su línea; el de un patrón de ficheros incluye el patrón culpable. Cerrar con cambios pregunta «¿Descartar los cambios?». Con movimiento reducido, los pasos cambian con un *fade*.
- **Tareas** y **Registro** añaden el filtro por **grupo de servidores** a sus chips, y Tareas permite agrupar la tabla por grupo.
- **Detalle de una tarea** (`#/tasks/<id>`): al pulsar una fila de la tabla, una tarjeta o un bloque del calendario (o Intro sobre ellos), se abre una vista propia de esa tarea; los controles de la fila (Copiar ahora / Cancelar, el interruptor y el menú ⋯) siguen haciendo lo suyo y no navegan, y un arrastre en el calendario no cuenta como clic. También se llega desde ⌘K ("Ver tarea…") y desde el panel del recurso en el esquema. Las rutas con parámetro (`#/tasks/<id>`, `#/servers/<id>`) entran en el historial: atrás y adelante del sistema funcionan, "← Tareas" vuelve a la pantalla anterior (o a la lista si se llegó por un enlace directo) y Escape hace lo mismo cuando ningún campo, menú ni diálogo lo usa.
  - **Cabecera**: icono del recurso con la identidad de su servidor, nombre, insignia de estado (el mismo vocabulario que las líneas del esquema, §14.3), servidor (enlaza a su detalle), acceso y contenedor; acciones Copiar ahora (o Cancelar), Pausar/Activar, Editar, Duplicar, Restaurar y Eliminar (con confirmación; al borrar vuelve a la lista).
  - **Secciones** (tarjetas en dos columnas, entrada escalonada con `smooth` + `stagger`; con movimiento reducido, *fade*): *Estado* (progreso en vivo con `LiveRun` mientras copia; si no, última y próxima copia, tamaño, espacio guardado y el último error), *Programación* (texto, expresión cron y las 5 próximas ejecuciones, `PreviewSchedule`), *Retención* (la línea temporal de 90 días del asistente, `PreviewRetention` con la tarea), *Destinos* (principal y copias con su anillo de espacio o de cuota, estado de conexión, versiones de la tarea allí, pendientes y fallidas, y si tienen retención propia; cada uno abre su panel), *Ejecuciones recientes* (las 10 últimas de 90 días con resultado y duración; cada una abre su Gantt de fases y su log), *Versiones* (la línea temporal del panel del recurso y las 8 últimas; cada una abre el Registro filtrado por la tarea y su fichero), *Tamaño y duración* (barras de las 24 últimas versiones) y *Qué se copia* (BD y tablas, o carpeta, *globs* y ficheros de exclusión §6.3.2, con el desglose por tablas o tipos).
  - **Datos**: `ListPlans`, `GetPlanDetail`, `PreviewSchedule`, `PreviewRetention`, `ListDestinations` y `ListRunOutcomes`, que devuelve además el inicio, la duración y el error de cada ejecución (`FinishedRunDto.startedAt`, `durationMs`, `error`). La UI solo elige y ordena lo que muestra (`features/tasks/detail/model.ts`); una versión sin sus copias (anterior a los destinos) cuenta en el principal.
- **Registro**: dos pestañas, **Copias** (§8.1) y **Actividad** (§8.2). Arriba, un **heatmap** de 12 semanas (copias correctas y fallidas por día) que filtra al hacer clic en un día. Listas virtualizadas, filtros como *chips* animados, búsqueda y exportación. El detalle de una ejecución muestra un **Gantt de fases** y el log. Una fila de **Copias** se despliega al pulsarla (Intro o Espacio con el teclado) y se pliega al volver a pulsarla, al hacer clic **fuera** de ella o con **Escape**; su menú ⋯, los diálogos que abre ("Comparar con…", la confirmación de "Eliminar") y los avisos emergentes no cuentan como "fuera". La fila se pliega con `quick` (con movimiento reducido, un *fade*). Las filas de **Actividad** no se despliegan: abren el detalle de su ejecución. Las versiones incrementales llevan la insignia "incremental · 120 MB nuevos de 4,2 GB" (§8.1) y su detalle, la sección *Deduplicación* (ficheros leídos y reutilizados, bytes nuevos y reutilizados); el menú de la versión añade **Exportar como zip…**. *Implementado* (issue #39): `VersionDto` lleva `format` (`zip` | `dedup`) y `dedup` (`DedupStatsDto`: bytes lógicos, nuevos sin comprimir y guardados, reutilizados, ficheros leídos y reutilizados, fragmentos totales y nuevos, época de la clave y si leyó todo); la UI decide por `format`, no por la terminación `.tree.zst`. En la columna de tamaño, el icono *Incremental* (`Layers`, con `aria-label` "Copia incremental deduplicada"), "343 MB nuevos de 48,4 GB" (el texto completo y los ficheros leídos y reutilizados en el *tooltip*) y una barra con lo que no cambió ("99 % sin cambios", o "lectura completa") en vez del ahorro de compresión. El informe (`GetVersionReport.dedup`, también en el HTML exportado) añade la sección *Deduplicación*. La misma insignia (`IncrementalBadge`) marca las tareas incrementales en la lista de **Tareas** (tabla y tarjetas) y el nodo del recurso en el **esquema** (`ResourceNodeDto.format` y `PlanSummaryDto.format`, leídos de las opciones de la tarea).
- **Contenedores**: esquema propio de servidores → proyectos compose → contenedores, con estado y métricas en vivo. Ver §14.8.
- **Apariencia** (servidores y grupos): en el editor, un selector con la **paleta de 12 colores de identidad** más un **círculo cromático** para un tono libre (con vista previa en vivo de la línea en sus estados: copiando, al día y aviso), y un selector de **icono**: rejilla con búsqueda de unos 60 iconos (servidor, base de datos, nube, tienda, edificio, globo, código, correo, etc.) o **"Subir imagen"** (arrastrar y soltar o selector de archivo, con recorte cuadrado previo). El nodo del esquema muestra el icono o la imagen dentro de un círculo con el color de identidad.
- **Importar desde `~/.ssh/config`** (Servidores → Importar): lee los `Host` (sin comodines) con `HostName`, `User`, `Port`, `IdentityFile` y `ProxyJump`, muestra una vista previa con lo que ya existe, y crea los servidores con su acceso SFTP (con el bastión del `ProxyJump`, si lo hay). Las claves se referencian por su ruta; con **agente SSH** (`SSH_AUTH_SOCK` en macOS/Linux, el agente de OpenSSH o Pageant en Windows) no hace falta pedir la frase de paso. La huella se confirma igual en la primera conexión (TOFU).
  - *Implementado*: el analizador (`infrastructure::daily::ssh_config`) sigue a OpenSSH en lo que importa: palabras clave sin distinguir mayúsculas, `clave valor` o `clave=valor`, comillas, `Include` con `~` y comodines en el nombre (relativos a `~/.ssh`, también dentro de un bloque, hasta 8 niveles), el primer valor gana en orden de fichero (lo anterior al primer `Host` y `Host *` sirven de valores por defecto), `%h`, `ProxyJump none` y solo el primer salto. `Match` y los patrones con comodines o negaciones no se importan (se listan). `PreviewSshImport` marca cada host como nuevo o existente (por nombre o dirección), propone un nombre libre y avisa de lo que falta (sin `User`, el usuario de este equipo; sin `IdentityFile`, `~/.ssh/id_ed25519` o el agente). `ImportSshHosts` crea cada servidor con `RegisterServer` (SFTP por clave, sin frase de paso) y lo anota en la actividad.
  - **Agente SSH** (`engines::ssh_auth`, común a SFTP, *exec*, terminales y túneles): una clave sin frase guardada se carga del fichero; si está cifrada, no existe o el servidor la rechaza, se prueban las identidades del agente (la de `<clave>.pub` primero, como mucho 5).
  - **Bastión (`ProxyJump`)**: el `Host` de destino se importa con un acceso SFTP que salta por el primer salto de `ProxyJump`. El analizador resuelve el bastión contra el propio fichero (`HostName`, `User`, `Port`, `IdentityFile`, con `user@`/`:port` explícitos si los hay); el acceso lleva ese login y su propia huella TOFU, y la vista previa muestra «vía bastión». Si el salto no se puede resolver, se avisa (`proxyJumpUnresolved`). Se sigue importando solo el primer salto.
- **Servidores**: tarjetas **agrupadas por grupo de servidores** (secciones plegables con cabecera de color y acciones de grupo), con arrastrar y soltar entre secciones y gestión de grupos (crear, renombrar, color, reordenar y borrar). Cada tarjeta muestra salud, latencia, accesos (con «+ Añadir acceso» al final de la lista) y tareas. "Probar acceso" lanza una animación de *handshake* (puntos que van y vuelven por la línea) con el resultado: versión, latencia y huella SSH a confirmar. El acceso Local tiene una carpeta opcional («Elegir carpeta…»), que la tarjeta muestra con el icono de pendrive si está en un volumen extraíble.
- **Asistente de servidores** (`ui/src/features/servers/wizard`): dar de alta un servidor y sus accesos es un asistente por pasos, con el mismo patrón que el de tareas (carril con los pasos a la izquierda, transición direccional, «¿Descartar los cambios?» al cerrar con algo sin guardar). Sustituye al antiguo formulario con todos los accesos a la vez; es la única forma de crear y editar un servidor.
  1. **Servidor**: alias, host (con «Es este equipo», que pone `localhost`) y, opcionales, grupo y apariencia. Al editar un servidor guardado, también su vigilancia del espacio (§10.9) y su límite de velocidad (§10.17), que se aplican al momento, y «Guardar y cerrar».
  2. **¿Qué quieres configurar?**: tarjetas agrupadas en *Ficheros* (SFTP/SSH, FTP/FTPS, carpeta de este equipo), *Bases de datos* (MySQL/MariaDB, PostgreSQL, MongoDB, Redis y SQLite) y *Contenedores* (Docker). Un acceso ya configurado se marca («Configurado · cambiar») y abre sus pasos rellenos; SQLite no es un acceso: su tarjeta abre SFTP (o la carpeta de este equipo, si el servidor es `localhost`) y se marca «Disponible con SFTP» cuando ya lo hay.
  3. **Los pasos del acceso**: SFTP y Redis, *Conexión*; FTP, *Conexión* y *Seguridad* (el puerto sigue al modo: 21 o 990); Docker, *Conexión* (vía, socket, monitorización y el aviso de `root`); carpeta de este equipo, *Carpeta*; MySQL, PostgreSQL y MongoDB, *Cómo llegar*, *Inicio de sesión SSH* (solo con túnel) y *Base de datos*. Todos terminan en **Probar**, que confirma la huella SSH o el certificado FTPS dentro del flujo (diálogo TOFU, §16). Se puede guardar sin probar.
  4. **Listo**: los accesos del servidor (con su huella confirmada o no, «Cambiar» y «Quitar», nunca el último), «Añadir otro acceso», «Finalizar» y «Crear una tarea de copia» (abre el asistente de tareas con el servidor, o en su carpeta si solo tiene la de este equipo).
  - **Deducciones**: el puerto de cada protocolo (22, 21/990, 3306, 5432, 27017, 6379), el usuario del inicio de sesión SSH anterior (SFTP, Docker o un túnel propio; el de SFTP para FTP), «Usar el usuario y la contraseña de SFTP» activado si el SFTP tiene contraseña, Docker por las credenciales SFTP si las hay (de este Mac si el host es `localhost`), Redis por SSH solo si hay SFTP, y las bases de datos por el propio servidor cuando ya hay SFTP (directas si no).
  - **SFTP ↔ túnel SSH**: con un acceso SFTP, el túnel de una base de datos por el propio servidor usa ese acceso («Usar el acceso SFTP de este servidor», preseleccionado; «Probar SSH» prueba el SFTP y confirma su huella). Sin SFTP, el inicio de sesión SSH que se escribe para el túnel **se guarda también como el acceso SFTP del servidor** («Guardarlo también como acceso SFTP», activado) y la base de datos lo usa con `credentials: sftp`: se escribe una vez y el servidor gana copias de ficheros y terminal. Por un bastión, el túnel tiene su inicio de sesión propio.
  - **Cuándo se guarda**: el dominio sigue exigiendo al menos un acceso (§6.2), así que no hay comandos nuevos: el primer acceso aceptado («Guardar acceso») registra el servidor (`RegisterServer`) y los siguientes lo actualizan (`UpdateServer`), igual que «Quitar». Con el backend real, que solo prueba lo guardado, «Probar» es «Guardar y probar»: guarda el servidor con ese acceso antes de la prueba («Probar SSH» de un túnel que crea el SFTP guarda solo el SFTP). Cerrar nunca pierde lo guardado ni guarda un acceso a medias; volver a otra tarjeta conserva lo escrito en la anterior.
  - **Teclado y accesibilidad**: cada paso es un formulario (Intro avanza), su título recibe el foco (el del alta, el campo del alias) y se anuncia «Paso N de M: …»; al intentar seguir con errores, el pie dice qué hacer y el foco va al primer campo marcado. Cada campo valida al escribir. Con movimiento reducido, los pasos cambian con un *fade*.
  - Se abre desde «Nuevo servidor» (pantalla Servidores, esquema, ⌘K y el paso *Servidor* del asistente de tareas), «Editar» (en el paso 1), «Añadir acceso» (tarjeta y detalle del servidor: en el paso 2) y «Cambiar» en cada acceso del detalle (sus pasos, rellenos).
  - *Límite de velocidad* (§10.17): en el paso *Servidor* del asistente al editarlo, el mismo editor que en los destinos y la casilla "Aplicar también a las bases de datos" (desactivada, con la explicación de que alarga la transacción del volcado).
  - **Detalle de un servidor** (`#/servers/<id>`): al pulsar una tarjeta (o Intro sobre ella) se abre una vista propia del servidor, con el mismo diseño que el detalle de una tarea (§14.4 "Detalle de una tarea": "← Servidores", Escape, atrás y adelante); sus controles (terminal, "Probar acceso", menú ⋯) no navegan. También desde ⌘K ("Ver servidor…"), el panel del servidor en el esquema y el servidor de una tarea. Cabecera: identidad, nombre, host, grupo y salud con su latencia; acciones Editar, Probar acceso, Copiar todo ahora (cada tarea activa que no esté copiando), Exportar y Eliminar (al borrar, vuelve a la lista). Las secciones son **las mismas que el panel del servidor** del esquema (estado, accesos con su candado, tareas y las ranuras de las *features*: espacio §10.9, repositorios Git §14.10, y los botones Explorar ficheros, Abrir terminal y Restaurar a un momento), dibujadas como tarjetas (`ServerSectionChrome = 'card'`): una sección de ranura sirve para los dos sitios sin cambios. La vista añade el pulso de salud, el estado de la huella y "Probar" en cada acceso, un resumen de sus contenedores (en marcha, con problemas, monitorización; enlaza a Contenedores) si tiene Docker, sus alertas abiertas (§10.10) y su actividad reciente. Cada tarea abre su detalle.
  - **Acceso a una BD por pasos** (MySQL y PostgreSQL): el editor muestra el acceso como una lista de pasos numerados (divulgación progresiva, no un asistente), cada uno con una línea que dice por qué está y una marca ✓ cuando está completo (`features/servers/model/dbSteps.ts`): 1) **Cómo llegar**: *Este mismo servidor* (por defecto al activar el túnel), *Otro servidor (bastión)* o *Directamente*, con el host de la BD visto desde el servidor (vacío = `127.0.0.1`) y, con bastión, su host; 2) **Inicio de sesión SSH** (solo con túnel): "Usar las credenciales SFTP" activado si el servidor tiene acceso SFTP (si no, usuario y clave propios con puerto 22 y `~/.ssh/id_ed25519` por defecto) y **Probar SSH**, que confirma la huella con el TOFU de siempre; 3) **Base de datos**: puerto, usuario, contraseña y TLS; 4) **Guardar y probar**: la prueba completa. Los pasos entran y salen con `spring.soft` (con movimiento reducido, *fade*).
- **Destinos**: tarjetas agrupadas en *En este Mac*, *Discos y pendrives*, *Red* (NAS, SFTP, FTP y WebDAV) y *Nube*, con icono, estado de conexión, espacio, cifrado, versiones y copias pendientes. El **asistente** tiene cuatro pasos: *Tipo* (los volúmenes montados aparecen ya detectados, con su sistema de ficheros y su espacio) → *Ubicación y acceso* (carpeta, servidor o bucket, credenciales y prueba con la animación `handshake`; en Drive, Dropbox y OneDrive se abre el navegador para autorizar) → *Cifrado* (contraseña dos veces, medidor de fortaleza, aviso de que no se puede recuperar y hoja de recuperación; opcional y desactivado por defecto) → *Resumen*. Los volúmenes tienen el botón **Expulsar**, que espera a que terminen las escrituras. Como en el resto de asistentes, cada paso es un formulario (Intro avanza), su título recibe el foco y se anuncia «Paso N de M: …»; el pie enumera todos los problemas del paso y, si hay cambios sin guardar, Escape o la X preguntan «¿Descartar los cambios?» (igual en el asistente de transferencia).
  - *Copias incrementales* (ADR-013): si el destino guarda versiones incrementales, la tarjeta y el panel muestran **físico** frente a **lógico** ("Ocupa 310 GB · guarda 4,1 TB de versiones · ahorro ×13") y, si la hay, la basura "3,2 GB pendientes de compactar". El panel añade la sección *Copias incrementales*: espacio atribuido y exclusivo por tarea (barra apilada con los colores de identidad de sus servidores), paquetes, épocas de la clave, última compactación y comprobación, y las acciones **Compactar ahora** (con la vista previa de `PreviewPrune`: liberará, descargará, subirá), **Comprobar todo** y, si hay daños, **Reparar**. En *Avanzado*, los umbrales de la compactación y el límite de reescritura en remotos.
    - *Implementado* (issue #39): la consulta `GetDedupRepository(destination)` → `DedupRepositoryDto?` (`None` sin I/O si el registro no tiene versiones incrementales disponibles en el destino; si las tiene, siempre responde: `physicalBytes`, `garbageBytes` y el `attributedBytes` de cada tarea quedan vacíos cuando el repositorio no se puede leer ahora —desconectado, bloqueado o dañado—, y `logicalBytes` y `versions` salen del registro). Lee `DedupRepositories::space` (un listado del destino y la caché local), así que la UI la pide solo en el panel y en la tarjeta de un destino conectado, y la guarda 1 min (la invalidan `destinations` y la compactación). La sección *Copias incrementales* del panel muestra el resumen, lo pendiente de compactar (o "Nada pendiente de compactar"), el espacio por tarea (barra apilada con el tono base de la identidad de su servidor, y la lista con lo atribuido, las versiones y lo que ocuparían sin deduplicar) y las acciones **Compactar ahora** y **Reparar**, que salen de la fila general de acciones y solo aparecen en los destinos con versiones incrementales. Pendientes: paquetes, épocas, última compactación y comprobación, `PreviewPrune`, **Comprobar todo** y los umbrales de *Avanzado*; el anillo del nodo del esquema sigue mostrando lo usado por las copias.
  - *Acceso remoto* (issue #62): el destino SFTP ofrece la misma autenticación que un acceso de servidor (`SshAuthFields`: contraseña o clave privada, frase de paso, «Elegir…» para la ruta y el agente SSH como respaldo). «Usar el acceso SFTP de…» copia host, puerto, usuario, método de autenticación, ruta de la clave y la huella ya confirmada de un servidor; la contraseña y la frase de paso no se leen del llavero y se escriben una vez. «Siguiente» ejecuta «Probar» automáticamente y la huella es obligatoria en destinos; al acertar, el asistente explora las carpetas del borrador (`BrowseDestination` con las credenciales en memoria, sin guardar antes). En FTP, el puerto sigue a la seguridad (`ftpPortFor`: 21 o 990 con FTPS implícito).
  - *Límite de velocidad* (§10.17), en el editor: subida y bajada (MB/s, sin límite por defecto) y franjas ("Añadir horario": días, desde, hasta y límites), con la frase resumen "Sin límite salvo de lunes a viernes de 9:00 a 18:00 (2 MB/s de subida)".
- **Git**: la pestaña de todos los repositorios de los servidores (§14.10).
- **Bases de datos**: una tabla, con el lenguaje de Tareas y Git, de **todas las bases de datos de todos los servidores**. La consulta `ListDatabases` da los accesos de BD de cada servidor (MySQL/MariaDB, PostgreSQL, MongoDB y Redis) y las bases de datos que copia alguna tarea (también las de un contenedor, RF-33, y los **ficheros SQLite**, ADR-007, con su ruta) con esas tareas (estado de su línea, última y próxima copia) y el tamaño y nº de tablas que midió su última copia; cada acceso lista en vivo sus bases de datos con su tamaño y nº de tablas (`BrowseSource`, 3 conexiones a la vez como mucho, esqueleto mientras llega y el error solo en las filas de ese acceso, así que un servidor que no responde no rompe la lista). MongoDB lista además la instancia entera ("Todas las bases de datos") y Redis es una fila por instancia (sus "tablas" son las bases de datos del *keyspace*). Un fichero SQLite no tiene lista en vivo: su fila sale de la tarea que lo copia, con el tamaño de su última copia, y sus tablas se leen en vivo al abrir el detalle. Columnas: motor (con su icono) y versión, servidor con su identidad, base de datos, tamaño, tablas, copias (las tareas con su estado, o "Sin copia" con **Crear tarea**, que abre el asistente con el servidor, el motor y la BD elegidos), última y próxima copia. Filtros (motor, servidor, grupo, "Sin copia"), búsqueda y orden por columna. Una fila (o Intro) abre el **detalle de la base de datos** (`#/databases/<servidor>/<acceso>/<bd>`, el mismo diseño que los otros detalles): datos, tareas que la copian, tablas con filas y tamaños (y el mapa por tamaño del panel del recurso), versiones de su primera tarea y las acciones Copiar ahora, Crear tarea, Explorar el último volcado (§14.13), Restaurar y Abrir tarea. ⌘K: "Ir a Bases de datos".
  - *Implementado*: en *Tipo*, la sección **En la nube** con *Almacenamiento S3* (icono `cloud`) y *WebDAV* (`globe`). En *Ubicación y acceso*, S3 elige el **proveedor** (Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, MinIO u otro, `ui/src/features/destinations/model/cloud.ts`) y rellena con sus *presets*: Amazon S3 con una lista de regiones y el endpoint derivado (no editable); R2 pide el **ID de la cuenta** y compone `https://<cuenta>.r2.cloudflarestorage.com` con región `auto`; B2 y Wasabi derivan `https://s3.<región>.backblazeb2.com` / `…wasabisys.com`; MinIO y "otro" piden el endpoint (MinIO con *path-style* activado). Bucket (ya creado: Arka no crea buckets), carpeta dentro del bucket (`arka`), access key ID y secret access key ("se guarda en el llavero"), y la casilla de *path-style* (forzada si el bucket tiene puntos o mayúsculas). WebDAV pide la URL (con el ejemplo de Nextcloud), usuario, contraseña o contraseña de aplicación y carpeta. El asistente avisa antes de probar si falta algo o si la URL no es `https://` (salvo en este equipo). "Probar" dice "Conectado en N ms · escritura y borrado comprobados". En *Resumen*, la ubicación como `s3://bucket/carpeta` o la URL, el proveedor por su nombre y, en S3, la nota "S3 no informa del espacio libre: fija un espacio máximo" junto al editor de espacio máximo, cuyo deslizador llega a 5 TB (no hay disco que lo limite). En el esquema y en las tarjetas, el tipo se muestra con el nombre del proveedor ("Cloudflare R2") y el anillo de un S3 con cuota es lo ocupado frente al máximo.
- **Restaurar** (§14.9): asistente para restaurar una BD, unos ficheros o un servidor completo a un momento, más el historial de restauraciones.
- **Ajustes**: destino por defecto de las tareas nuevas, staging (ubicación y espacio libre), concurrencia, **Segundo plano** (§14.15: "Iniciar Arka con macOS / Windows / Linux" con su explicación propia de cada sistema —barra de menús, área de notificación junto al reloj, bandeja del sistema—, leído siempre del plugin de autoarranque y con el motivo en línea si el sistema no deja cambiarlo; "Al iniciar: solo en segundo plano / abrir la ventana"; "Mostrar Arka en el Dock" en macOS; en Windows, cómo fijar el icono del área de notificación; en Linux, la extensión AppIndicator de GNOME), notificaciones, tema, idioma, movimiento reducido, **monitorización de contenedores** (sección *Contenedores*: interruptor de pausa global y lista de los servidores con acceso Docker, cada uno con su modo Desactivada / Al mirar / Siempre; usa `set_container_monitoring_paused`, `set_container_monitoring` y `GetContainerMap`), **Red** (§10.17: límite general de subida y bajada y sus franjas, con una vista de la semana como la del calendario §14.16 que pinta las franjas con su límite, y la lista de destinos y servidores con límite propio), **Actualizaciones** (§16.3) y diagnóstico.

### 14.5 Sistema de diseño

La cabecera del esquema reparte las métricas en columnas con separadores, icono, valor y etiqueta en dos alturas. La barra del filtro de grupos deja libres los accesos a la lista y al alta. El lienzo lleva una trama de puntos estable al ampliar. Las filas de tareas dan prioridad a la identidad, el título, el estado y la última ejecución. Los detalles de retención se consultan al señalar y abrir el recurso. Los botones de navegación activos usan la señal cian sobre una superficie translúcida.


En el esquema, el equipo se dibuja sobre órbitas SVG sin tarjeta de fondo, con barra de ocupación debajo. El Mac mini es isométrico. La luz de actividad y el halo responden a ejecuciones reales. El equipo se eleva 6 px al señalarlo y las tarjetas de origen y destino, 2 px, sin desplazar sus conectores. En movimiento reducido se omiten los desplazamientos. El degradado `--action-gradient` identifica la acción principal y `--transfer-gradient` el avance de una operación, sin sustituir el color de pausa ni los avisos. Los diálogos difuminan 7 px el fondo.


| Token | Uso | Oscuro | Claro |
|---|---|---|---|
| `--bg-0` / `--bg-1` / `--bg-2` | lienzo / paneles / nodos | `#090F19` / `#0E1725` / `#111C2C` | `#F3F7FC` / `#FFFFFF` / `#FFFFFF` |
| `--grid-dot` | rejilla de fondo | `#1B2B40` | `#DBE4F0` |
| `--signal` | marca: navegación activa y equipo | `#53DCFF` | `#00759A` |
| `--fg-1` / `--fg-2` / `--fg-3` | texto; `--fg-3` es el mínimo legible (AA) | `#E8EBF0` / `#A7BBD1` / `#92A5BD` | `#0E1218` / `#485062` / `#5F6878` |
| `--fg-ok` / `--fg-warn` / `--fg-err` / `--fg-info` | un estado como **texto o icono** (AA también sobre su tinte); los `--line-*` son para rellenos, trazos y puntos | `#34D399` / `#FBBF24` / `#F87171` / `#60A5FA` | `#097350` / `#8A5A0B` / `#B3202F` / `#1D4ED8` |
| `--line-active` | copiando / al día | `#34D399` (*glow* `#34D39966`) | `#0E9F6E` |
| `--line-warn` | aviso | `#FBBF24` | `#B7791F` |
| `--line-err` | error | `#F87171` | `#D92D3F` |
| `--line-off` | desactivada / sin conexión | `#3A4150` | `#B8BFCB` |
| `--accent` | acciones principales, selección | `#34D399` | `#0B7D57` |
| `--info` | foco, enlaces | `#60A5FA` | `#2563EB` |
| `--identity-1` … `--identity-12` | **colores de identidad** de servidores y grupos (también los grupos de contenedores): 12 tonos repartidos por el círculo cromático, **excluyendo** los rojos y ámbares de estado. Cada uno se deriva en las tonalidades `vivid`, `glow`, `base`, `muted` y `faint` (OKLCH) para los estados de línea (§14.3) | contraste AA sobre `--bg-0`/`--bg-2` | equivalentes en tema claro |

- **Tipografía**: *Inter Variable* para la UI y *JetBrains Mono* para cifras, rutas, hashes y logs, con `tabular-nums`.
- **Escala**: 11 (mínimo) / 12 / 13 / 14 / 16 / 20 / 28 / 40; solo los textos que escala el zoom del esquema usan otros tamaños. Radios 4 / 6 / 8 / 12 / 20 (los nodos usan 16 y los contenedores de grupo, 22). Espaciado en la escala de Tailwind.
- **Cifras y frases**: la monoespaciada (`.num`) es para cifras sueltas, rutas, hosts, hashes y código; una frase con números («hace 4 min», «2 servidores · 3 tareas») va en la fuente de la interfaz con dígitos fijos (`.tnum`).
- **Foco**: un único anillo global de 2 px en `--info`.
- **Cómo se aplica**: la skill [`arka-theme`](../.claude/skills/arka-theme/SKILL.md) (qué usar en cada caso) y `ui/src/design-system/theme.test.ts`, que comprueba el contraste AA de los tokens y que las vistas usan los tokens y los presets.
- **Iconos**: `lucide-react` más iconos propios de motores y protocolos, y siluetas de Mac en SVG monocromo. Los destinos usan `hard-drive`, `usb`, `server`, `globe` y `cloud`, sin logotipos de marca: el proveedor se nombra en texto.
- Los nodos son "tarjetas de cristal mate": fondo `--bg-2`, borde de 1 px y sombra suave. El estado se expresa en el **borde izquierdo de 3 px** y en el halo, nunca rellenando toda la tarjeta de color.

### 14.6 Catálogo de animaciones

Todas parten de presets en `ui/src/design-system/motion.ts`.

| Preset | Valores | Uso |
|---|---|---|
| `instant` | 90 ms `easeOut` | hover, foco, toggles |
| `quick` | 160 ms `[0.2, 0, 0, 1]` | menús, tooltips, chips |
| `smooth` | 280 ms `[0.2, 0, 0, 1]` | paneles, cambio de vista |
| `spring.snappy` | stiffness 500 · damping 35 | indicador de navegación, reordenar |
| `spring.soft` | stiffness 180 · damping 22 | expansión de nodos, panel lateral, entrada de un destino al conectarse |
| `draw` | 500 ms `easeInOut` sobre `pathLength` | aparición de líneas |
| `flow` | partículas con núcleo luminoso, 1,2–4 emisiones/s a densidad normal, con separación mínima de 32 px de pantalla al alejar el zoom, velocidad = f(MB/s) | línea en estado Copiando; tráfico de red de un contenedor (opcional, §14.8) |
| `celebrate` | 600 ms: el anillo se cierra → ✓ se dibuja → onda | copia correcta (recurso + Mac) |
| `alarm` | 300 ms, *shake* 3 ciclos ±4 px | error (una sola vez); contenedor detenido con error |
| `ambient` | 2,4 s `easeInOut` en bucle | latido del punto de salud (servidores y contenedores en marcha) |
| `stateCrossfade` | 400 ms | cambio de estado de línea o de nodo |
| `warnBlink` · `pendingDrift` | 2 s / bucle lineal | latido de la insignia ⚠ de una línea en aviso y guiones que avanzan (también contenedor degradado o arrancando) |
| `progressSpring` · `countUp` | spring / 600 ms | progreso interpolado y cifras vivas (también barras de CPU y memoria) |
| `stagger` | 30–40 ms | entrada escalonada de listas y de nodos hijos |
| `handshake` | puntos que van y vuelven por la línea | prueba de acceso a un servidor |
| `reduced` | *fade* de 120 ms | sustituto de todo lo anterior con movimiento reducido |

Las transiciones CSS usan los mismos presets a través de `--motion-*` (`duration-quick`, `duration-smooth`…): `applyMotionTokens()` los escribe en `<html>` y, con movimiento reducido, los acorta a 120 ms como mucho. Los bucles son clases de `loops.css`, que se paran con movimiento reducido y se pausan con la ventana oculta. El tema y el movimiento se aplican antes del primer pintado (`applyAppearance.ts`).

**Zoom semántico**: con más de 12 servidores, el esquema arranca con todos plegados (una línea por servidor). Por debajo de un zoom de 0,42, las tarjetas muestran solo el nombre y el estado en grande; el detalle aparece al acercarse.

Microinteracciones: *count-up* en todas las cifras vivas, cambio de unidad (MB → GB) con *crossfade*, progreso interpolado con `useSpring`, *morph* de los iconos de estado (anillo → ✓/✕), *skeleton shimmer* en las cargas, entrada escalonada de listas (30 ms, máx. 8 elementos), *toasts* con física de muelle y transiciones de ruta con `AnimatePresence` (más View Transitions donde WKWebView lo soporte).

### 14.7 Rendimiento y accesibilidad

- Solo se animan `transform`, `opacity`, `stroke-dashoffset` y `pathLength`; `filter` (el *glow*) solo en las líneas en estado Copiando.
- Las partículas se dibujan en una **única capa `<canvas>`** superpuesta al esquema, con un `requestAnimationFrame` compartido y no como cientos de nodos DOM. Se pausan con la ventana oculta o minimizada (`visibilitychange`, también al ocultar la ventana de Tauri) y no corren cuando la app está solo en la barra de menús; con la ventana oculta también se pausan las consultas periódicas y el progreso en vivo, que se reanudan al mostrarla.
- `prefers-reduced-motion` y el ajuste "Movimiento reducido" eliminan las partículas (la línea pasa a su tono vivo con un patrón rayado estático), los latidos y las sacudidas, y dejan *fades* de 120 ms. **El estado siempre tiene también icono y texto** (y `aria-label` en cada nodo y línea).
- El esquema se puede recorrer con el teclado (Tab entre nodos, flechas para moverse por las conexiones, Enter para abrir el panel).
- Presupuesto: un *frame* de menos de 16 ms con 30 servidores, 60 recursos y 5 ejecuciones (prueba automatizada con Playwright y trazas de rendimiento).

### 14.8 Pestaña Contenedores

> Responde a: *¿están en marcha los servicios de mis servidores?*, *¿cuál está consumiendo de más?* y *¿cuál se ha caído o se reinicia en bucle?*

Es una *feature* propia (`ui/src/features/containers`) que **reutiliza** del esquema principal el lienzo de React Flow, la tarjeta de nodo (`NodeCard`), el zoom semántico, el plegado y el panel lateral.

> **Implementado** (fase 2): el layout es por **columnas fijas** (servidor → proyecto → contenedor, o grupo → contenedores en hasta 3 columnas) y los bloques de cada servidor se reparten en columnas equilibradas; no hace falta ELK. El tráfico opcional se dibuja con el desplazamiento de guiones de la línea (`stroke-dashoffset`, velocidad según la red), no con la capa de partículas. Los *sparklines* son canvas. Los textos van en su propio espacio de i18n (`containers`). Los grupos de contenedores usan iconos de la biblioteca (no imágenes subidas). La pestaña solo aparece si algún servidor tiene acceso Docker. La insignia del esquema principal (`ContainerBadge`) lee `GetContainerMap` y nunca abre conexiones. No hay nodo "Este Mac": los datos no viajan al Mac, así que el esquema se lee de izquierda a derecha, de servidor a contenedor.

```
 ✓ 36 de 38 en marcha   ⟳ 1 reiniciando   ✕ 1 detenido con error   ⏸ 1 servidor sin monitorizar     [Solo problemas]  🔍
 ╭─ web-01 · Docker 27.3 ──────╮      ╭─ shop (compose) ─╮      ╭─ shop-db · mysql:8.4 ──────────╮
 │ ● monitorizando · 2 s  [◉]  │──┬──▶│ 3 contenedores   │──┬──▶│ ● en marcha · healthy · 4 d    │
 │ 8 CPU · 32 GB               │  │   ╰──────────────────╯  │   │ CPU ▇▇▁▁▁ 12 %  ▁▂▃▂▁          │
 ╰─────────────────────────────╯  │                         │   │ MEM ▇▇▇▇▁ 1,9/4 GB             │
                                  │                         │   ╰────────────────────────────────╯
                                  │                         │   ╭─ shop-api · shop/api:2.1 ──────╮
                                  │                         └──▶│ ⟳ reiniciando · 4 en 10 min    │  (ámbar)
                                  │                             ╰────────────────────────────────╯
                                  │   ╭─ traefik · traefik:3 ──────────╮
                                  └──▶│ ● en marcha · 21 d · ↓ 3 MB/s  │
                                      ╰────────────────────────────────╯
 ╭─ crm-db · Docker ───────────╮      ╭─ ··· último inventario: hace 3 d ···╮
 │ ○ monitorización desactivada│┈┈┈┈┈▶│ 4 contenedores (sin datos en vivo)  │
 │ [ Activar ]                 │      ╰─────────────────────────────────────╯
 ╰─────────────────────────────╯
```

**Disposición**

- Columna izquierda: **servidores** con acceso Docker. Columna central: **proyectos compose** (si dos o más contenedores comparten la etiqueta). Columna derecha: **contenedores**. Un contenedor sin proyecto cuelga directamente de su servidor.
- Las reglas de plegado y de zoom semántico son las de §14.3: con más de 12 servidores arranca todo plegado, y un servidor plegado muestra una línea agregada con el estado más relevante y un contador "12 contenedores". Un proyecto compose también se puede plegar.
- Filtros como *chips* (estado, servidor, proyecto), búsqueda por nombre o imagen y el conmutador **Solo problemas**, que oculta los contenedores en marcha y sanos.
- Arriba, la franja de KPIs con *count-up*.

**Activar y desactivar (por servidor)**

- El nodo del servidor tiene un **interruptor de monitorización** `[◉]` con tres posiciones: *Desactivada* (`Off`), *Al mirar* (`OnDemand`) y *Siempre* (`Always`). Cambiarlo despacha `SetContainerMonitoring` y queda en la auditoría.
- El nodo dice **siempre** si hay conexión: "● monitorizando · 2 s", "◌ conectando…", "○ monitorización desactivada" o "✕ Docker no responde: permiso denegado en /var/run/docker.sock".
- Con `Off`, el servidor y sus contenedores se dibujan con el **último inventario conocido**, atenuados al 50 % y con "último inventario: hace 3 d"; no hay métricas. El botón **Activar** lo pasa a `OnDemand`.
- Si la pausa global está activa, una banda arriba lo indica ("Monitorización pausada · Reanudar") y ningún servidor se conecta.
- Al salir de la pestaña o al ocultar la ventana, la UI vacía su lista de servidores mirados y, con `OnDemand`, las conexiones se cierran a los 30 s.

**Estados de un contenedor** (nodo y línea servidor → contenedor)

| Estado | Condición | Línea y nodo | Animación |
|---|---|---|---|
| **En marcha** | `Running` y salud `None` o `Healthy` | Verde sólido tenue, 2 px | Latido del punto de estado (`ambient`) |
| **Arrancando** | `Created`, o `Running` con salud `Starting` | Verde discontinua | `pendingDrift` |
| **Degradado** | `Unhealthy`, `Restarting`, bucle de reinicios, CPU > 90 % durante 1 min o memoria > 90 % del límite | Ámbar | `warnBlink` |
| **Detenido con error** | `Exited` con código ≠ 0, OOM o `Dead` | Roja, cortada con ✕ | `alarm` una sola vez, después estática |
| **Detenido** | `Exited` con código 0 | Gris punteada | Ninguna |
| **Pausado** | `Paused` | Gris discontinua con icono ⏸ | Ninguna |
| **Sin datos** | Monitorización `Off`, pausa global, Docker inaccesible o servidor `Offline` | Gris oscuro discontinua; nodo desaturado con "último dato hace X" | Ninguna |

Prioridad para la línea agregada de un servidor o proyecto plegado: detenido con error > degradado > arrancando > en marcha > pausado > detenido > sin datos.

**Contenido del nodo de contenedor**: nombre, `imagen:tag` (monoespaciada), estado con icono y texto, salud, uptime, reinicios, puertos publicados y, solo con datos en vivo, **CPU %** y **memoria usada/límite** como barras interpoladas (`progressSpring`) con un *sparkline* de 10 min, más red ↓↑ en bytes/s. Las cifras usan `tabular-nums` y cambian de unidad con *crossfade*.

**Agrupación**

- Un selector arriba a la izquierda cambia la vista: **Agrupar por servidor** (servidor → proyecto compose → contenedor, la descrita arriba) o **Agrupar por mis grupos** (grupo → contenedor). La elección se recuerda.
- En la vista por grupos, la columna izquierda son los **grupos** en su orden, con *Sin grupo* al final. Cada nodo de grupo muestra su color (borde izquierdo y punto), icono, nombre, "9/10 en marcha", el estado agregado y la suma de CPU y memoria. Cada contenedor lleva una etiqueta con su servidor (`web-01`).
- En la vista por servidor, cada contenedor muestra el **punto de color de su grupo**, así que la organización se ve en las dos vistas.
- **Crear**: nodo fantasma "+ Nuevo grupo" al final de la columna de grupos, o "Nuevo grupo con la selección" tras seleccionar varios contenedores (⇧ + clic o lazo).
- **Asignar**: arrastrar un contenedor (o un proyecto compose entero) y soltarlo sobre un grupo. El destino se resalta al pasar por encima (`instant`) y el nodo vuela a su nuevo sitio con la transición de posiciones del layout (`spring.soft`), mientras su línea se redibuja (`draw`). También desde el menú contextual "Mover a grupo ▸" y desde el panel lateral.
- **Reglas**: el editor del grupo permite añadir patrones (nombre o imagen, en todos los servidores o en uno) con una **vista previa en vivo** de qué contenedores entran y cuáles se quitarían a otro grupo (`PreviewGroupMembership`).
- **Ordenar**: arrastrar los grupos en la columna (`spring.snappy`). Renombrar con doble clic, cambiar color e icono desde su menú, y plegarlos como un servidor.
- Los grupos también sirven de **filtro** (*chips*) en la vista por servidor.
- **Movimiento reducido**: los nodos cambian de sitio con un *fade* de 120 ms, sin vuelo.

**Tráfico (opcional)**: el conmutador "Mostrar tráfico", desactivado por defecto (calma por defecto, §14.1), dibuja en la capa de canvas partículas (`flow`) cuya velocidad depende de la red del contenedor, solo si supera 100 KB/s.

**Panel lateral** (clic en un contenedor): métricas de 10 min (CPU, memoria, red y E/S), puertos, montajes, redes, etiquetas, salud con el último resultado del *healthcheck* e historial de transiciones desde el registro de actividad. **No se muestran variables de entorno**. **Fase 3** (RF-32, RF-33):
- **Logs**: los trozos de `docker logs` se decodifican como UTF-8 **entre lecturas** (un carácter partido no se vuelve `�`), se agrupan (≤ 16 KiB o 50 ms) antes de enviarlos a la UI y `tail` se limita a 10 000 líneas.
- **Acciones**: Reiniciar, Parar, Arrancar y Ver logs, solo con la monitorización activa (si no, desactivadas con el motivo). Un diálogo nombra el contenedor y su servidor; para **parar o reiniciar hay que escribir su nombre**. Si el contenedor tiene tareas de copia de BD, parar avisa en ámbar ("sus copias fallarán"). Si hay una copia o una restauración de ese servidor en curso, el diálogo dice que espera a que termine.
- **Logs**: un visor con fuente monoespaciada, *stderr* marcado con icono y etiqueta, últimas 100/500/1000/5000 líneas, seguir en vivo, marcas de tiempo, filtro y copiar. "Los logs no se guardan".
- **Consumo en el tiempo**: gráficas 24 h / 7 d / 30 d (CPU media y máximo, memoria y su límite, red y E/S) dibujadas en canvas, sin animación con movimiento reducido; los huecos (nadie mirando con `OnDemand`) no se interpolan.
- **Copias de BD**: en contenedores `mysql`/`mariadb`/`postgres`, "Crear tarea de copia": motor, usuario, contraseña (al llavero), "Probar y listar bases de datos", BD, nombre, programación y retención; y la lista de tareas que ya copian ese contenedor.

**Servidor en el panel**: versión de Docker, CPU y memoria totales del host, suma de consumo de sus contenedores, modo de monitorización y motivo del último error.

**Movimiento reducido**: sin latidos, guiones, partículas ni sacudidas; las barras cambian con un *fade* de 120 ms. Cada nodo y línea lleva icono, texto y `aria-label` ("shop-api, reiniciando, 4 reinicios en 10 minutos").

**Rendimiento**: mismo presupuesto que el esquema (< 16 ms por *frame*) con 30 servidores y **300 contenedores**. Las métricas llegan como un único evento por servidor y se aplican en un `requestAnimationFrame`; los *sparklines* se dibujan en canvas, no en SVG por punto.

---

### 14.9 Pantalla Restaurar

Se entra desde la navegación (**Restaurar**), desde el panel de un recurso o de un servidor en el esquema ("Restaurar…" y "Restaurar servidor a un momento…"), desde una versión del registro y desde ⌘K.

**Asistente** (*stepper* con transición direccional, como el de tareas):

1. **Qué**: elegir un servidor y marcar qué restaurar, como tarjetas seleccionables: 🛢 la BD, 📁 los ficheros o **ambos**. Si se entra desde una versión concreta, este paso y el siguiente vienen ya rellenos.
2. **Cuándo**: una **línea temporal con un carril por recurso** (BD arriba y ficheros abajo, un punto por versión, las protegidas con 📌). Un **cursor vertical** que se arrastra elige el instante, y en cada carril se ilumina la versión que se usará (la última anterior al cursor, `PointInTimeResolver`). Al pasar el ratón por un punto se ven la fecha, el tamaño y el contenido; un clic fija esa versión solo para ese carril. Si las versiones elegidas están separadas más de 1 h, aparece un aviso ámbar con la diferencia.
3. **Dónde**: una tarjeta por elemento.
   - **BD**: "Crear una BD nueva" (por defecto, con el nombre propuesto `shop_restaurada_20261126`) o "Reemplazar `shop` en web-01", en este u otro servidor MySQL. Se puede elegir **todas las tablas o solo algunas**, con un explorador con *checkboxes* que sale del manifiesto de la versión.
   - **Ficheros**: "Al servidor, en su ruta original", "Al servidor, en otra ruta" o "A una carpeta de este equipo" (selector de carpeta del sistema). Selección de subcarpetas o ficheros con un árbol del contenido de la versión y la política de conflictos (Saltar —por defecto—, Sobrescribir o Conservar ambos), con el recuento previo de conflictos. Los valores por defecto no reemplazan nada; "Deshacer" sí abre el asistente con "Reemplazar" y "Sobrescribir" en la ruta original.
4. **Seguridad**: el interruptor **"Hacer una copia del estado actual antes de restaurar"**, activado por defecto y explicado ("podrás deshacer la restauración"). Si se reemplaza una BD, un campo pide **escribir su nombre** para confirmar; si se sobrescriben ficheros en el servidor, **escribir la ruta**, con el número de ficheros que ya existen allí (el botón final no se activa hasta que coinciden).
5. **Resumen**: un mini-esquema con las líneas **invertidas** (Mac → servidor), lo que se escribirá y dónde, el tamaño, el tiempo estimado y el botón **"Restaurar"** (en rojo si hay algo que se reemplaza).

Cada paso es un formulario (Intro avanza), su título recibe el foco al cambiar de paso y una región `aria-live` anuncia «Paso N de M: …». La tarjeta ocupa el alto disponible (descontando el dock) con `min-h-0`, de modo que el pie con **Siguiente**/**Restaurar** sigue visible en la ventana mínima; solo se desplaza el contenido del paso.

**Durante la restauración**: en el esquema, la línea del recurso pasa al estado **Restaurando** (azul, partículas hacia el servidor). En el dock aparece el trabajo con una sub-barra por elemento y su fase. Al terminar, la onda del nodo del servidor (no la del Mac) celebra el éxito.

**Resultado**: una tarjeta por elemento con sus filas o ficheros restaurados, los avisos y la duración, el enlace al log y, si hubo copia previa, el botón **"Deshacer: restaurar la copia previa"**, que abre el asistente ya rellenado con esas versiones.

**Historial**: debajo del asistente, la lista de restauraciones (fecha, servidor, elementos, resultado, duración), cada una con su detalle (Gantt de fases por elemento y log). En el Registro, la pestaña Actividad las incluye con la categoría *Restauración*.

### 14.10 Vista Git

**Pestaña Git** (entrada nueva, junto a Contenedores): una sola tabla, con el lenguaje de la tabla de Tareas, de **todos los repositorios de todos los servidores** (`ListGitRepositories` sin servidor). Columnas: servidor con su identidad, ruta, rama actual, commit corto y mensaje, árbol de trabajo (limpio / N modificados / N sin seguimiento, y "probables" en solo lectura), por delante y por detrás del remoto (↑ ↓), modo (comandos SSH, este equipo o "Solo lectura · FTP") y cuándo se detectó. El estado de cada fila es el `GetGitStatus` en vivo, pedido **perezosamente con 4 a la vez como mucho** (cada uno abre una conexión), con un esqueleto mientras llega y el error en la propia fila (servidor sin conexión); la UI solo cuenta lo que lista el estado (`features/git/model/table.ts`). Filtros como *chips* (servidor, grupo, modo y "Con cambios"), búsqueda por ruta o rama y orden por cualquier columna; "Detectar repositorios" (en todos los servidores o en uno, `DetectGitRepositories`) y "Añadir ruta…" (`AddGitRepository`, que abre la vista del repositorio). Una fila (o Intro) abre la vista Git de ese repositorio. Vacía, invita a detectar. ⌘K: "Ir a Git".


Se abre desde el panel de un servidor en el esquema (sección **Repositorios**, con una insignia de rama en el nodo del servidor si tiene alguno), desde la pantalla Servidores y desde ⌘K ("Abrir repositorio…").

- **Cabecera**: ruta, rama actual (*chip*), commit corto con su mensaje, *ahead/behind* respecto al remoto (↑2 ↓5) y el estado del árbol: "limpio", o "3 modificados · 1 sin seguimiento" con la lista desplegable. En modo **solo lectura**, una insignia "Solo lectura · FTP" y el motivo.
- **Grafo de commits al estilo GitKraken**: cada rama tiene un **carril de color** (colores de una paleta propia de ramas, coherente con los de identidad) con curvas suaves en los *merges* y las bifurcaciones; cada commit es un **nodo circular** con el avatar o las iniciales del autor; las **etiquetas** de rama local, remota y *tag* van en píldoras a la izquierda, y `HEAD` se marca con un halo. Desplazamiento virtualizado y paginación al bajar (miles de commits fluidos). La disposición de carriles es un algoritmo puro, con tests.
- **Seleccionar**:
  - un commit abre el panel de detalle (autor, fecha, mensaje completo, padres y ficheros cambiados con `+/-`, este último solo en modo Commands);
  - una rama la resalta en el grafo, atenuando el resto, y ofrece las acciones.
- **Acciones** (modo Commands): **Fetch**, **Pull** (con el desplegable *ff-only*, *merge* o *rebase*), **Checkout** de una rama (doble clic en la etiqueta, o arrastrar la etiqueta `HEAD` a otra rama) y **Forzar…** (checkout forzado o *reset --hard* a un commit).
  - Las operaciones destructivas abren un diálogo rojo con el **impacto calculado** (`preview`), la opción de copia previa activada y la confirmación escribiendo el nombre de la rama.
  - Durante la operación, los commits nuevos de un *pull* **entran animados** desde arriba en su carril y `HEAD` se desplaza con un muelle hasta su nueva posición.
- **"Abrir terminal aquí"**: abre la terminal (§14.11) en la carpeta del repositorio.
- **Movimiento reducido**: sin entradas animadas; solo *fades*.

**Detalle de lo implementado** (`ui/src/features/git`): la vista es una ventana casi a pantalla completa (`GitWindow`). El **algoritmo de carriles** (`model/lanes.ts`, puro y con tests) recibe los commits hijos antes que padres y devuelve por fila la columna del nodo y los segmentos de arriba y de abajo: un commit ocupa el carril más a la izquierda que lo esperaba, los demás carriles que lo esperaban convergen en él (la bifurcación), el primer padre sigue en su carril y color y cada padre más de un *merge* abre carril y color nuevos (o se une al que ya lo espera); los carriles libres de la derecha desaparecen. Los colores son tonos de la paleta de identidad (`model/colors.ts`). Las píldoras muestran como mucho dos refs por commit (+N con el resto); doble clic en una rama hace *checkout*. El halo de `HEAD` es una capa que se desplaza con `spring.snappy`; los commits que llegan entran desde arriba con `spring.soft` (con movimiento reducido, sin desplazamiento). El arrastre de la etiqueta `HEAD` y el resalte de una rama quedan para más adelante. "Ver ficheros" abre el explorador (§14.12) en la ruta del repositorio, que también aparece en sus **Lugares**; "Abrir terminal aquí" usa `OpenTerminalButton` (§14.11).

### 14.11 Terminal

- **Dónde**: un panel inferior, que se puede desplegar y ampliar a pantalla completa, con **pestañas** (una por sesión) y el nombre e icono de identidad del servidor en cada pestaña. Se abre desde el panel del servidor ("Abrir terminal"), desde la vista Git ("Abrir terminal aquí"), desde las tarjetas de Servidores y desde ⌘K.
- **Cuándo está disponible**: en servidores con acceso **SFTP/SSH** (misma autenticación y misma verificación TOFU de la huella) y en el servidor **Este Mac** (la shell local del usuario). Con solo FTP o solo BD, el botón aparece deshabilitado con el motivo ("FTP no permite abrir una terminal").
- **Emulador**: `xterm.js` (con *addons* `fit`, `web-links` y `search`) y colores tomados del tema de la app. Admite copiar y pegar, buscar (⌘F), el tamaño de letra con ⌘+/⌘−, el redimensionado (`resize` del PTY) y 256 colores o *truecolor*.
- **Backend**: un PTY por sesión (`russh` con `request_pty` + `shell`, o `portable-pty` en local). La salida llega por un **canal de Tauri** (`tauri::ipc::Channel`) en binario, sin eventos JSON, y la entrada sube por un comando. Al cerrar la pestaña, la sesión se cierra. Si la conexión se cae, la pestaña lo indica y ofrece "Reconectar".
- **Privacidad**: Arka **no graba** lo que se escribe ni lo que se muestra. En la actividad solo queda "Terminal abierta en web-01 (14:02–14:20)" (categoría `terminal`; en aviso, con "· se perdió la conexión", si la conexión cayó).

**Detalle de lo implementado**

- **Contexto** `application::terminal`: `OpenTerminal` y `CloseTerminal` son comandos (no transaccionales: no escriben nada hasta que la sesión acaba); la consulta `ListTerminalTargets` dice, por servidor, si puede abrir una terminal (`ssh` o `local`) o por qué no (`hostKeyUnknown`, `ftpOnly`, `databaseOnly`, `noShell`), con la misma regla que aplica `OpenTerminal` (`terminal_access`). La entrada y el tamaño **no** son comandos CQRS (no se validan, trazan ni auditan tecla a tecla): van directos al registro en memoria `TerminalSessions` (16 sesiones como mucho), como la telemetría. No hay agregado ni migración: una sesión es estado del runtime.
- **SSH** (`engines::ssh_pty::ssh`): el login del acceso SFTP y **solo hacia una huella ya confirmada** (sin huella, ni siquiera conecta; una huella distinta corta antes de autenticar). `pty-req` con `xterm-256color` y `shell`; en una carpeta, `exec` de `cd -- '<ruta>' || true; exec "$SHELL" -l` (ruta entre comillas simples, sin caracteres de control). Un canal que acaba sin `exit-status` ni cierre pedido es una conexión **perdida**.
- **Local** (`engines::ssh_pty::local`, `portable-pty`): la shell de inicio de sesión del usuario (macOS, Linux) o PowerShell sobre ConPTY (`pwsh` si existe; Windows), en la carpeta pedida o en el *home*, con `TERM=xterm-256color` y `COLORTERM=truecolor`. Cerrar envía `SIGHUP` (o `TerminateProcess`).
- **IPC**: `open_terminal(serverId, cwd?, cols, rows, output, ended)` con dos canales: `output: Channel<ArrayBuffer>` (bytes en bruto, `InvokeResponseBody::Raw`) y `ended: Channel<TerminalEndDto>` (una vez). Además `write_terminal`, `resize_terminal`, `close_terminal`, `list_terminal_targets`, `close_all_terminals` (al cargar la página: las sesiones de una página anterior ya no tienen pestaña) y `open_terminal_link(url)` (solo `http(s)`, en el navegador del sistema).
- **UI** (`features/terminal`): panel en el flujo de la ventana, bajo la pantalla; el dock de ejecuciones flota encima (`--term-h`). Plegado (solo la tira de pestañas), a su altura (arrastrando el borde) o a pantalla completa. Una instancia de `xterm.js` por pestaña, que sobrevive al cambiar de pestaña y al reconectar. Atajos: ⌘F (⌃⇧F), ⌘+ / ⌘− / ⌘0; en Windows y Linux, ⌃⇧C / ⌃⇧V copian y pegan. Colores: tokens `--term-*` de los dos temas. API para otras *features* (`features/terminal/entry.ts`): `openTerminal({ serverId, cwd?, serverName? })`, `<OpenTerminalButton>` y `useTerminalAvailability`.

### 14.12 Explorador de ficheros del servidor

Una ventana de trabajo sobre los ficheros de un servidor, al estilo de un cliente SFTP moderno, integrada con las copias.

- **Dónde**: "Explorar ficheros" en el panel del servidor y en el de un recurso de ficheros (se abre en su ruta), en las tarjetas de Servidores, en la vista Git ("Ver ficheros") y en ⌘K. Funciona con **SFTP, FTP/FTPS y carpetas locales**. Con solo acceso a BD, el botón aparece deshabilitado con el motivo.
- **Interfaz**: barra de ruta con *breadcrumbs* editables, botones atrás y adelante, lista o cuadrícula con iconos por tipo (nombre, tamaño, fecha, permisos, propietario), ordenación, filtro instantáneo y **selección múltiple**. A la izquierda, accesos rápidos: las raíces de las tareas, el *home*, `/var/www` y los repositorios Git detectados. Con flechas y Enter se navega; Espacio abre la **vista rápida**.
- **Subir**:
  - **arrastrando** ficheros o carpetas desde el Finder o el Explorador (evento de *drag-and-drop* de Tauri) a la lista o a una carpeta concreta, que se ilumina al pasar por encima;
  - o con el botón "Subir…".
  
  Cada fichero se escribe de forma **atómica** (temporal + `rename`). Si ya existe, se pregunta: sobrescribir, saltar o conservar ambos, con "aplicar a todos".
- **Descargar**: arrastrando de la lista al Finder (*drag-out* nativo) o con "Descargar a…" (diálogo del sistema). Las carpetas se descargan enteras.
- **Cola de transferencias**: un panel con cada subida y descarga (progreso, velocidad y ETA), cancelable, con reintento ante errores transitorios. Usa un semáforo propio (2 transferencias por servidor) para no frenar las copias, y la *power assertion* mientras dure.
- **Eliminar, renombrar y crear carpetas**: eliminar pide confirmación con el recuento ("3 ficheros y 1 carpeta con 240 elementos, 1,2 GB"). Si lo eliminado está **cubierto por una tarea de copia**, el diálogo lo recuerda ("Hay una copia de hace 2 h que lo incluye") y lo enlaza.
- **Editar ficheros de texto**:
  - Un editor integrado (**CodeMirror 6**) con resaltado de sintaxis por extensión (PHP, JS/TS, JSON, YAML, `.env`, Nginx, Apache, SQL, Markdown, shell…), búsqueda y reemplazo, números de línea y el tema de la app.
  - Detecta si el fichero es binario (no se edita, solo se ofrece la vista rápida) y respeta la codificación (UTF-8 y Latin-1), los finales de línea y el BOM. El límite es de 5 MB; por encima se ofrece descargar.
  - **Guardado seguro**: `write_atomic` con la precondición `Unchanged`. Si alguien cambió el fichero en el servidor desde que se abrió, Arka avisa y ofrece ver las diferencias, sobrescribir o recargar. ⌘S guarda; las pestañas con cambios sin guardar llevan un punto.
  - Los ficheros que suelen tener secretos (`.env`, `wp-config.php`…) se abren con un aviso discreto, y su contenido nunca va a los logs.
- **Integración con las copias** (gracias al índice de §12.3): en el menú de un fichero, **"Versiones en las copias"** lista las versiones donde aparece, con sus fechas y su huella. Desde ahí se puede **comparar** con la actual (diff de texto) o **restaurar** esa versión en el servidor, con el asistente de §14.9 precargado.
- **Auditoría**: subidas, eliminaciones, renombrados y ediciones quedan en la actividad (categoría `files`), con la ruta y el tamaño y nunca el contenido.
- **Movimiento reducido**: sin animaciones al soltar ni en la cola; solo cambios de estado.

**Detalle de lo implementado** (contexto `application::files`, `infrastructure::files`, `ui/src/features/files`):

- **Consultas** (nunca escriben; regla en `app/tests/architecture.rs`): `GetFileExplorer` (accesos con su candado, ruta inicial —con el acceso Local, su carpeta si existe (§6.2); si no, la raíz de la primera tarea, si no el *home*, si no `/`— y lugares), `ListRemoteDir`, `OpenTextFile`, `PreviewDelete` (recuento hasta 20.000 entradas, y las tareas que lo cubren con su última versión), `PreviewUpload`, `ListTransfers`, `GetFileVersions` y `ReadVersionFile` (el fichero dentro de la versión, para el diff). **Comandos** (no transaccionales: nunca se retiene una transacción de SQLite mientras responde un servidor): `CreateRemoteFolder`, `RenameRemotePath`, `DeleteRemotePaths` (un trabajo de la cola, nunca la raíz), `SaveTextFile` (devuelve `Saved{stamp}` o `Conflict{current}`), `WriteIgnoreFile` (el `.arkaignore` de una carpeta, §6.3.2), `EnqueueUpload`, `EnqueueDownload`, `CancelTransfer`, `RetryTransfer` y `ClearTransfers`. Además, en la app, `pick_download_folder` (también «Elegir carpeta…» del acceso Local) y `pick_upload_files` (diálogos del sistema).
- **El sello** de lo que abrió el editor es tamaño + fecha + SHA-256 de los bytes leídos (puerto `ContentHasher`); el texto viaja con `\n` y se guarda con su codificación (UTF-8 con o sin BOM, o Latin-1 si no era UTF-8 válido), sus finales de línea (LF/CRLF, el mayoritario) y su BOM. Un carácter que no cabe en Latin-1 se avisa y se ofrece "Guardar como UTF-8". Binario: un NUL, un BOM UTF-16 o más de un 10 % de caracteres de control en los primeros 8 KB.
- **Cola** (`TokioTransferQueue`): semáforo propio de 2 por servidor, *power assertion* mientras haya trabajos, 3 intentos con *backoff* ante errores transitorios, y "Reintentar" reanuda (los ficheros ya hechos no se repiten). Una subida es un trabajo por elemento soltado; la elección ante un nombre ocupado vale para todo el elemento (dentro de una carpeta, para cada fichero). Una descarga nunca sobrescribe en este equipo: añade " (1)", " (2)"… `files://transfers` (≤ 5 Hz) lleva la cola entera. Las descargas no se anotan en la actividad (no cambian el servidor).
- **Arrastrar desde el Finder / Explorador**: en Tauri, `onDragDropEvent` de la ventana (rutas reales y posición física); la carpeta destino es la fila bajo el puntero (`data-drop-dir`), una miga de la ruta o la carpeta actual. *Drag-out* al Finder: pendiente (Tauri 2 no lo ofrece sin un *plugin*); entretanto, "Descargar a…".
- **Editor**: CodeMirror 6 con `@codemirror/search` (⌘F), `@codemirror/lang-php`, `@codemirror/lang-sql` y los modos de `@codemirror/legacy-modes` (JS/TS/JSON, YAML, TOML, `.env`/INI, Nginx, shell, CSS, HTML/XML, Python, Dockerfile) más dos analizadores propios (Markdown y Apache); se carga perezosamente con el primer fichero. El diff es de líneas (Myers) con el contexto plegado.
- **"Versiones en las copias"**: las tareas de ficheros del servidor cuya raíz cubre la ruta y, de cada una, hasta 200 versiones disponibles cuyo índice lista el fichero (solo índices de al lado); "Restaurar esta versión…" abre el asistente de §14.9 con esa versión y solo ese fichero (`RestorePreset.selection`).

### 14.13 Explorador de datos de un volcado

Para **ver qué hay dentro de una copia de BD** sin restaurarla en ningún servidor: comprobar un dato, buscar un registro borrado o revisar cómo estaba una tabla ayer.

- **Dónde**: "Explorar datos" en una versión de BD (Registro, informe de la versión, línea temporal del panel del recurso y paso *Cuándo* de la restauración) y en ⌘K.
- **Preparación** (con progreso, cancelable):
  1. Arka lee el `.sql` de la versión en *streaming* (descifrándolo si hace falta, §16.1) y lo **convierte a una base SQLite temporal** en el staging (`staging/explore/<id>.sqlite`).
  2. Antes de empezar, el diálogo muestra el tamaño estimado y deja elegir **todas las tablas o algunas**, y **completa o muestra** (por ejemplo, las primeras 10.000 filas de cada tabla) para volcados grandes. Los recuentos y tamaños salen del índice de la versión (§12.3).
  3. La conversión usa un **traductor de dialecto** sobre el formato conocido del volcado (`sqlparser` con el dialecto MySQL o PostgreSQL):
     - tipos: enteros → `INTEGER`; `DECIMAL` → `TEXT` (sin perder precisión); fechas → `TEXT` ISO; binarios → `BLOB`; `ENUM`/`SET`/`JSON` → `TEXT`;
     - comillas y escapes: `\'`, `\n`, `0x…`, `b'…'`;
     - `COPY … FROM stdin` de PostgreSQL;
     - se conservan las claves primarias y, opcionalmente, los índices.
     
     Vistas, rutinas y triggers **no se convierten**: se listan con su SQL original para consultarlos.
- **Interfaz**:
  - **Tablas**: una lista a la izquierda con el recuento de filas, el tamaño y una búsqueda.
  - **Datos**: una hoja virtualizada (millones de filas fluidas) con columnas tipadas, ordenación y filtro por columna, una barra de filtros combinables y un **inspector de celda** (JSON formateado, texto largo, BLOB en hexadecimal o como imagen si lo es). Paginación por bloques.
  - **SQL**: un editor CodeMirror con dialecto SQLite, **autocompletado de tablas y columnas**, ejecución con ⌘⏎, resultados en la misma hoja, historial de consultas, varias pestañas de consulta y **exportar resultados** a CSV o JSON.
  - **Estructura**: columnas, tipos originales y traducidos, claves e índices, y el `CREATE TABLE` original de MySQL o PostgreSQL.
  - Una cabecera con la versión (servidor, BD y fecha) y la insignia **"Copia temporal · solo lectura · no afecta al servidor"**.
- **Seguridad y recursos**:
  - La base temporal se abre **en solo lectura** (`PRAGMA query_only`), así que `INSERT`, `UPDATE`, `DROP`… se rechazan con un mensaje claro ("Para modificar datos, restaura la versión en una base de datos").
  - Cada consulta tiene un **tiempo máximo** (interrumpible con el botón Detener) y un **máximo de filas** devueltas.
  - Se comprueba el espacio libre antes de convertir.
  - La base temporal se **borra al cerrar** el explorador, y también al arrancar si quedó alguna.
  - Los datos nunca van a los logs.
- **Rendimiento**: la conversión corre en un hilo de trabajo con un semáforo propio (1 a la vez, para no competir con las copias), inserta por lotes en transacciones grandes y crea los índices al final. El progreso se ve por tabla.

**Detalle de lo implementado**

- **Comando y consultas**: abrir es un **comando** (`OpenDataExplorer`, §9.2) con progreso, como un trabajo: valida que la versión es una copia de BD `Available` de MySQL/MariaDB o PostgreSQL (el motor sale de su tarea o, si ya no existe, del índice), comprueba el espacio libre con la estimación del índice (`SQLITE_FACTOR_PERCENT` = 120 % de la sección del volcado de cada tabla elegida, escalado por la muestra; más el tamaño del zip si el destino no es un volumen local) y encola la conversión. Navegar, ejecutar SQL y exportar son **consultas** (§9.3): el sandbox no puede escribir. Las sesiones son efímeras (en memoria, `ExplorerSessions`): no hay migración ni eventos de dominio, y los datos nunca van a los logs (solo nombres de tabla y recuentos).
- **Conversión** (`engines::dump_to_sqlite`): un hilo bloqueante con rusqlite (la misma `libsqlite3-sys` que sqlx) alimentado por un canal acotado; la lectura asíncrona del `.sql` de la versión no espera a SQLite. MySQL: `SqlSplitter` de la restauración (comillas, comentarios ejecutables, `DELIMITER ;;`), `CREATE TABLE` con `sqlparser` (dialecto MySQL; si no lo entiende, un analizador tolerante de la lista de columnas) y un lector rápido de los `INSERT` multi-fila (`\'`, `\0`, `\Z`, `0x…`, `X'…'`, `b'…'`, `_binary`). Las *stand-ins* de vistas de mysqldump se ignoran. PostgreSQL: `PgSplitter` (*dollar quoting*, `E'…'`, comentarios anidados, metacomandos `\restrict`/`\connect`) y `COPY … FROM stdin` en formato texto (`\N`, escapes, octal, `\x`; `bytea` en hexadecimal). Transacciones de 50 000 filas, cancelación cada 2 000 filas y entre sentencias, *journal* desactivado (es una base desechable). Una conversión fallida o cancelada no deja nada.
- **Tipos** (`dump_to_sqlite::types`):

  | Origen | SQLite | Tipo en la hoja |
  |---|---|---|
  | `TINYINT`…`BIGINT`, `YEAR`; `smallint`, `integer`, `bigint`, `serial` | `INTEGER` | entero |
  | `BIGINT UNSIGNED`, `SERIAL` y `BIT(64)` de MySQL | sin afinidad (`""`): los valores por encima de 2⁶³ − 1 se guardan como texto exacto y se ordenan detrás de los enteros | entero / bit |
  | `TINYINT(1)`, `BOOL`; `boolean` (`t`/`f` → 1/0) | `INTEGER` | booleano |
  | `BIT(n ≤ 63)` (`0x…` y `b'…'` → su valor) | `INTEGER` | bit |
  | `DECIMAL`, `NUMERIC`, `money` | `TEXT` con todos los dígitos (la hoja los ordena y filtra como números) | decimal |
  | `FLOAT`, `DOUBLE`; `real`, `double precision` (`NaN` como texto) | `REAL` | real |
  | `DATE`, `DATETIME`, `TIMESTAMP`, `TIME`; `date`, `timestamp[tz]`, `time[tz]` | `TEXT` tal como se volcaron (ISO; las fechas cero se conservan, con aviso) | fecha / fecha y hora / hora |
  | `CHAR`, `VARCHAR`, `TEXT`…; `text`, `varchar`, `inet`, `interval`, `xml`… | `TEXT` | texto |
  | `ENUM`, `SET`; tipos enumerados de PostgreSQL | `TEXT` | enumerado |
  | `JSON`; `json`, `jsonb` | `TEXT` | JSON |
  | `uuid` | `TEXT` | UUID |
  | `BINARY`, `VARBINARY`, `BLOB`…, espaciales; `bytea` | `BLOB` | binario |
  | arrays de PostgreSQL | `TEXT` con su literal (`{1,2,3}`) | array |
  | otro | sin afinidad (el valor tal cual) | otro |

  Un texto que no es UTF-8 se guarda como `BLOB` con aviso; las columnas generadas (`GENERATED … AS`) no tienen valores en el volcado y no se crean (aviso).
- **Claves e índices**: en MySQL la clave primaria va en el `CREATE TABLE`; en PostgreSQL llega después de los datos (`ALTER TABLE … ADD CONSTRAINT`) y se conserva como un índice único al final. Los índices secundarios son opcionales (`createIndexes`), se crean al final y nunca los de expresiones, `FULLTEXT` ni `SPATIAL` (se listan como no creados). En SQLite los índices de MySQL se llaman `<tabla>.<índice>`. Una tabla de otro esquema de PostgreSQL se llama `esquema.tabla`, como en el resto de Arka.
- **Solo lectura** (`SqliteSandbox`, infraestructura): `SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only` + `trusted_schema = OFF`; una sentencia cada vez; solo `SELECT`, `WITH`, `VALUES`, `EXPLAIN` y `PRAGMA` informativos (sin `=`), y además `sqlite3_stmt_readonly`. Lo demás (`INSERT`, `DROP`, `ATTACH`, `VACUUM INTO`, `PRAGMA query_only = OFF`…) se responde como `readOnly` sin ejecutarse, y la UI explica "Para modificar datos, restaura la versión en una base de datos".
- **Límites** (`ExplorerLimits`): 30 s por sentencia (un *progress handler* cada 1 000 pasos de la VM la interrumpe al pasar el tiempo o al pulsar Detener), 10 000 filas por defecto (100 000 como mucho), 2 000 caracteres por celda y 64 bytes de cabecera de BLOB en la hoja y los resultados, 16 MB en el inspector y 1 000 000 de filas (sin cortar celdas) en la exportación.
- **Hoja**: `ORDER BY` y filtros en SQL con parámetros (`LIKE` con `%` y `_` escapados; los numéricos comparan enteros exactos y decimales como número) y `rowid` en cada fila para leer la celda entera.
- **Ciclo de vida**: `TokioExplorerRuntime` (semáforo de 1, propio) → `ExplorerPipeline` (la versión en su sitio si el destino es un volumen; si no, una copia en `staging/<id>` que se borra al acabar) → `Ready`, `Failed` o `Cancelled`. Cerrar el explorador, cerrar Arka (`Backend::shutdown`) y arrancarla borran las bases temporales.
- **Cifrado**: las versiones cifradas (fase 3, §16.1) aún no existen; cuando lleguen, el pipeline descifrará en *streaming* antes del conversor.
- **Pruebas**: conversión valor a valor contra MySQL 8.4 y MariaDB 11 con los datos difíciles de la prueba de ida y vuelta, y contra PostgreSQL 16 con `pg_dump` (`engines/tests/dump_to_sqlite.rs`); rechazo de escrituras, tiempo máximo, Detener, límite de filas, filtros y limpieza (`infrastructure::explorer`); y de extremo a extremo, convirtiendo mientras corren dos copias en el runtime multihilo (`app/tests/explorer_e2e.rs`).

### 14.14 Centro de notificaciones

> Responde a: *¿qué ha ido mal mientras no miraba?* y *¿qué sigue pendiente?*

- **Campana** en la barra superior, con una insignia del número de alertas **no leídas** (roja si alguna es crítica, ámbar si no). Al pulsarla se abre un **panel desplegable** con las últimas 20 (agrupadas por *Hoy*, *Ayer* y *Anteriores*) y el enlace "Ver todas", que abre la **vista completa** (ruta propia, también en ⌘K "Notificaciones"). Con ⌘⇧N se abre el panel.
- **Cada alerta**: icono del tipo en el color de su gravedad (✕ rojo crítico, ⚠ ámbar aviso, ⓘ informativa) más el icono e identidad del servidor o destino, título ("Copia fallida · shop (web-01)"), el motivo en una línea ("Credenciales rechazadas"), cuándo ("hace 20 min", y "4 veces desde ayer 03:15" si se repite), su estado (**abierta** o **resuelta** "se resolvió sola hace 2 h") y las **acciones** que tocan: Ver (abre el detalle: ejecución, restauración, servidor, destino, versión o contenedor), Reintentar ("Copiar ahora"), Entregar ahora, Comprobar espacio, Confirmar huella o Resolver.
- **Vista completa**: pestañas **Abiertas** (por defecto) y **Todas**; filtros como *chips* (tipo, gravedad, servidor, grupo, destino, tarea) y búsqueda; "Marcar todo como leído" y "Limpiar resueltas"; lista virtualizada. Con todo bien, el vacío dice "Todo en orden" con el esquema en miniatura en calma.
- **Animación**: una alerta nueva entra en el panel con `spring.soft` y la campana hace un único balanceo (`alarm` suave, solo si es crítica); la insignia cambia de número con `countUp`. Al resolverse sola, la alerta se atenúa y baja a "Resueltas" con `stateCrossfade`. Con movimiento reducido, solo *fades* de 120 ms. El estado nunca va solo en color: icono y texto siempre, y `aria-live="polite"` para las nuevas.
- **Relación con los *toasts***: el aviso emergente de `app://notification` sigue existiendo y su "Ver" lleva a la alerta. Un *toast* que se cierra sigue en el centro.
- **Detalle de lo implementado**: la vista completa es la ruta `#/notifications` (`ui/src/features/alerts`). **Leídas**: las del panel desplegable se marcan leídas cuando lleva abierto 1,5 s (se han visto); en la vista completa, al actuar sobre una alerta o con "Marcar todo como leído". Las acciones según el tipo: Ver (ejecución, restauración, servidor, versión), Copiar ahora (`runFailed`), Comprobar espacio (`lowSpace` de un servidor), Confirmar huella (`hostKeyChanged`, abre el editor del servidor) y Resolver (abiertas). La insignia de disco del nodo del servidor (§14.3) muestra solo el porcentaje ("2,6 %") por anchura; el texto completo ("2,6 % libre · /var/www") va en su *tooltip* y en su `aria-label`.

### 14.15 Arka en segundo plano: barra de menús y área de notificación

> Responde a: *¿va todo bien?* sin abrir la ventana. Es lo que se ve la mayor parte del tiempo en un Mac mini que copia de noche.

**Icono** (generado en Rust a partir de la silueta del barco del logo, simplificada para 16–22 pt; en macOS el barco va en el color de la barra —una imagen *template* que la barra tiñe sola cuando no lleva color—, en Windows y Linux en el color del acento sobre fondo transparente, legible en barras claras y oscuras). El icono **nunca se anima**: cada estado es una imagen fija y, salvo en reposo y en pausa, lleva un **punto de color** en la esquina superior derecha, separado del barco por un anillo transparente:

| Estado | macOS | Windows y Linux | Punto |
|---|---|---|---|
| En reposo, todo bien | barco (*template*) | barco en el acento | ninguno |
| Copiando o restaurando | barco en el color de la barra con punto verde | barco en el acento con punto verde | verde `#34C759` |
| Alerta abierta (aviso) | barco en el color de la barra con punto ámbar | igual | ámbar `#FF9F0A` |
| Alerta crítica (copia fallida, servidor caído, sin espacio) | barco en el color de la barra con punto rojo | igual | rojo `#FF3B30` |
| Copias en pausa | barco con dos barras de pausa (*template*) | barras en el acento | ninguno (las barras dicen "pausa" por su forma) |

Los estados se combinan con prioridad copiando > crítica > aviso > pausa > reposo, y el *tooltip* lo dice con texto ("Arka · copiando shop (62 %)", "Arka · 2 alertas"), así que nunca depende solo del color. Los tres colores son los del sistema de macOS (`systemGreen`, `systemRed`, `systemOrange`), con el mismo significado que `--line-active`, `--line-err` y `--line-warn`, y se distinguen a 16 px en barras claras y oscuras.

**Panel rápido** (clic izquierdo en macOS y en Windows; una ventana web pequeña, sin marco, de 360 × hasta 520 px, anclada al icono —geometría propia y pura (`app/src/tray/panel.rs`): la barra es la franja entre el monitor y su área de trabajo, el panel se abre hacia el otro lado, centrado en el icono y dentro del área de trabajo; `tauri-plugin-positioner` no se usa—, que se cierra al perder el foco):

- **Cabecera**: el estado general en una frase con su icono ("Todo al día · 12 tareas", "1 copia fallida", "Copiando 2 de 12") y el espacio libre de este Mac.
- **En curso**: cada copia o restauración activa con su barra interpolada, fase, velocidad y ETA, y el botón cancelar.
- **Alertas abiertas**: las 3 más recientes del centro de notificaciones (§14.14) con su acción directa y "Ver todas".
- **Próximas copias**: las 3 siguientes ("shop · hoy 03:15").
- **Acciones**: Copiar todo ahora · Pausar copias ▸ (1 h, hasta mañana, hasta que las reanude) · Abrir Arka · Ajustes.
- Mismo sistema de diseño y presets de movimiento que la app; con movimiento reducido, sin animaciones. Se puede recorrer con el teclado y cada elemento tiene `aria-label`.
- Si el panel no se puede crear (por ejemplo, sin aceleración gráfica), el clic abre el menú nativo.

**Menú nativo** (clic derecho, o ⌃clic en macOS): Abrir Arka · el estado en texto (no seleccionable) · Copiar todo ahora · Pausar copias ▸ · Notificaciones (n) · Iniciar con la sesión ✓ · Salir de Arka (⌘Q). Al salir con copias en curso, Arka pregunta "Hay 2 copias en curso: ¿esperar a que terminen, cancelarlas o volver?". El cierre ordenado espera a las tareas con un plazo **total** (5 s, no 5 s por tarea) y aborta lo que quede; si el cierre lo pide el sistema (`RunEvent::Exit`, un cierre de sesión), se cancelan los tokens y solo se espera, 8 s como mucho, a la limpieza de las ejecuciones y restauraciones (`Backend::stop_runs`: reanudar un contenedor en pausa, borrar una BD a medias); no se espera a las tareas que podrían necesitar el hilo principal.

**Pausar copias** (`PauseSchedule(until?)` / `ResumeSchedule`): el planificador no lanza copias programadas mientras dure la pausa (las que tocaban se tratan como *misfires* al reanudar, según la política de cada tarea, §10.1); "Copiar ahora" sigue funcionando; las copias en curso no se tocan. La pausa se guarda (sobrevive a un reinicio), aparece en el esquema como una banda "Copias en pausa hasta las 18:00 · Reanudar", queda en la actividad y la avisa el icono.

**Ventana y Dock**:

- Cerrar la ventana la oculta (ya en §10.1); Arka sigue en la barra de menús. La primera vez se avisa una sola vez: "Arka sigue copiando desde la barra de menús".
- macOS: el ajuste **"Mostrar Arka en el Dock"** (por defecto, solo mientras la ventana está abierta) cambia la política de activación (`Regular` con la ventana abierta, `Accessory` al cerrarla), así que con la ventana cerrada no hay icono en el Dock ni en ⌘⇥.
- Windows: con la ventana cerrada no hay botón en la barra de tareas; el icono del área de notificación puede quedar oculto en el desplegable "^", y Ajustes explica cómo fijarlo.
- Arrancar con la sesión (`--hidden`) no abre la ventana: solo aparece el icono.

**Contrato**: el panel rápido es una segunda ventana (`label: "tray-panel"`) que usa las mismas consultas y eventos que la ventana principal (`GetSchematic` resumido en la consulta `GetTrayStatus`, `run://progress`, `readmodel://invalidated`) y las *capabilities* mínimas de una ventana de solo lectura más los comandos de sus acciones: `get_tray_status`, `pause_schedule`, `resume_schedule`, `run_all_plans_now`, `cancel_run`, `cancel_restore`, `open_main_window`, `resize_tray_panel`, `hide_tray_panel` y `get_update_status` (§16, `app/tests/capabilities.rs`).

**Implementación**:

- **Icono**: `app/src/tray/icon.rs` dibuja el barco (casco con proa alzada y tres pilas de contenedores) en una rejilla de 24 unidades con supermuestreo 4 × 4: 44 px en macOS (22 pt a 2×), 32 px en Windows y Linux. Las insignias (el punto de color o las dos barras de pausa) van en la esquina superior derecha separadas del barco por un anillo transparente. Una imagen *template* de macOS es solo negro + alfa (la barra la tiñe), así que no puede llevar color: el barco sin punto y la pausa siguen siendo *template*, y con punto la imagen es normal, con el barco en la tinta de la barra (casi negro en una barra clara, casi blanco en una oscura) y el punto en su color; imagen y marca de *template* se cambian a la vez (`set_icon_with_as_template`) para que no parpadee. La apariencia de la barra es la efectiva del botón del elemento de estado (`NSStatusItem.button.effectiveAppearance`), que sigue al tema del sistema y, con la barra translúcida, al fondo de escritorio; el controlador la vuelve a leer cada 2 s mientras se ve un punto y solo redibuja si cambia. El icono solo se redibuja al cambiar de estado o de apariencia: nada de fotogramas, así que tampoco depende de "reducir movimiento". `cargo test -p arka-app -- --ignored export_tray_icon_renders` escribe `docs/ui/screenshots/15x-tray-icon-*.png` (barra clara y oscura, macOS y Windows, y la versión de 16 px ampliada). Las prioridades y los textos (`tray/state.rs`) son puros y probados: el *tooltip* añade las alertas o la pausa cuando no son el estado principal ("Arka · 2 copias en curso · 1 alerta").
- **Clics**: en macOS y Windows, el izquierdo abre el panel y el derecho el menú; ⌃clic en macOS abre el menú (se detecta con `NSEvent.modifierFlags`). En Linux el área de notificación solo informa de menús: cualquier clic abre el menú nativo. Si el panel no se puede crear, el clic izquierdo pasa a abrir el menú.
- **Panel**: la ventana carga la misma app Vite con `window.__ARKA_VIEW__ = 'tray'` (en el navegador, `?view=tray`), y `main.tsx` carga en diferido solo `features/tray`. El panel mide su contenido y pide su altura en px de CSS (`resize_tray_panel`, de 160 a 520 px lógicos, conservando el anclaje); Escape lo cierra (`hide_tray_panel`). **Unidades** (corregido en 0.1.1, el panel salía a la mitad de su tamaño en pantallas 2×): la geometría (`panel::placement`) se calcula en los píxeles físicos del monitor del icono —el rectángulo del icono, el monitor y su área de trabajo— con la escala **de ese monitor**; la ventana recibe siempre un tamaño lógico (360 × alto) y la posición en las unidades del sistema: física en Windows (sus coordenadas de pantalla lo son; primero se mueve para que Windows la reescale a los ppp del monitor y luego se le da el tamaño) y lógica (física ÷ escala) en macOS y Linux. El monitor del icono se busca en macOS por la posición del puntero en puntos (`monitor_from_point` usa puntos allí, píxeles físicos en Windows). "Ver", "Ver todas", "Abrir Arka" y "Ajustes" llaman a `open_main_window(target?)`, que muestra la ventana principal y emite `app://navigate` (destino nuevo `{ kind: 'alerts' }`: el centro de notificaciones). Un clic en el icono justo después de que el panel pierda el foco no lo vuelve a abrir (alterna).
- **Pausa**: el planificador consulta la pausa en cada *tick* (almacén con caché, `SqliteBackgroundStore`); mientras dura no decide disparos ni mueve `last_fire`, así que al reanudar las que tocaban son *misfires* (`RunOnce` lanza una, `Skip` las descarta). Una pausa vencida la termina el propio planificador: la borra, la anota en la actividad ("terminó la pausa") e invalida `['tray']` y `['activity']`. "Hasta mañana" es mañana a las 08:00 hora local. Una pausa con fin dura como mucho un año.
- **Salir con copias en curso**: diálogo nativo (funciona con la ventana oculta) con "Esperar a que terminen", "Cancelarlas" y "Volver". Esperar suspende el planificador (sin persistir) y sale cuando no queda ninguna copia ni restauración; cancelar es el apagado ordenado, que cancela y limpia.
- **Ventana y Dock**: la política de activación sigue a la ventana (`Regular` al mostrarla, `Accessory` al ocultarla) salvo con "Siempre". El primer cierre de la ventana muestra una notificación del sistema, una sola vez para siempre (`settings.close_hint_shown`), con el texto de cada sistema. Con `--hidden` (el elemento de inicio siempre arranca así) no se abre la ventana salvo que el ajuste "Al iniciar: abrir la ventana" esté activo.
- **Inicio con el sistema**: el menú ("Iniciar con la sesión ✓") y Ajustes leen siempre el estado real del plugin (LaunchAgent en macOS, clave `Run` en Windows, fichero `.desktop` XDG en Linux), nunca una copia. Si no se puede leer, el elemento del menú se desactiva y Ajustes explica el motivo sin mover el interruptor.

**Pruebas**: el controlador del icono (`drive`) con un `TraySurface` falso para cada combinación de estados y su prioridad, sin redibujar mientras copia y redibujando el punto al cambiar la apariencia de la barra; las imágenes del icono (las *template*, un solo color y alfa; los puntos, con su color y su anillo; legibles a 16 px); la geometría del panel a escala 1, 1,25, 1,5 y 2, junto al borde derecho y en un segundo monitor; el planificador en pausa (no lanza, reanuda con *misfires*, sobrevive a un reinicio); vitest del panel; e2e del panel en el navegador como ruta propia; y la comprobación manual en macOS y Windows, que no se puede automatizar.

### 14.16 Calendario de copias

> Responde a: *¿cuándo se copia cada cosa y se pisan entre sí?*

- Una vista de **semana** (y de día) con una fila por servidor o por grupo y un bloque por cada ejecución prevista, del color de identidad de su servidor y con la **duración media** de sus últimas copias como ancho. Las ejecuciones pasadas de la semana se ven atenuadas con su resultado (✓, ✕ o ⚠).
- Se marcan los **solapes** que pueden frenar las copias (dos del mismo servidor, más de las que permite la concurrencia o dos que escriben en el mismo destino), y las franjas de pausa (§14.15) y de verificación.
- **Arrastrar un bloque** cambia la hora de la tarea (con vista previa de las próximas 5 y la expresión cron resultante); las tareas con cron complejo se abren en el editor. Las tareas «Al conectarlo» aparecen en una franja aparte.
- Se abre desde la navegación (dentro de Tareas, como pestaña **Calendario**) y desde ⌘K. Movimiento: los bloques entran escalonados (`stagger`) y al soltarlos se recolocan con `spring.snappy`; con movimiento reducido, sin animación.

**Detalle de lo implementado**

- **`GetCalendar(from, to)`** (≤ 31 días): cada tarea con servidor, grupo, identidad, carril (`scheduled`, `manual` u `onConnect`: las tareas «Al conectarlo» van en su franja, sin bloques previstos ni arrastre), etiqueta, cron y si se arrastra (`drag`, `editor`, `none`); la duración media de sus últimas 10 copias correctas (10 min estimados si no hay); los disparos desde ahora y las ejecuciones reales del rango con su resultado; los **solapes** (`daily::calendar::overlaps`, un barrido puro sobre las previstas y en curso: un servidor por encima de su límite, por encima del límite global y dos que escriben en el mismo destino según los destinos de sus tareas, el principal y las copias (`written_destinations`) —*Este Mac* no cuenta: lo comparten todas y su entrega es local—); y las franjas de pausa y de verificación.
- **Arrastrar**: `PreviewRetime(plan, from, to)` aplica `retime` (puro): en `M H * * *` cambia la hora; en `M H * * 1-5` solo si es el mismo día; en `M H * * D` o `M H D * *` también el día; lo demás abre el editor. Devuelve el cron, su etiqueta y los 5 siguientes disparos; guardar es un `UpdatePlan`. Con el teclado, ←/→ mueven el bloque 15 min.
- **UI** (`features/tasks/calendar`): modelo de posiciones puro (semana ISO, filas por servidor o grupo, sub-carriles de bloques que se solapan, 22 px/h en la semana —que se desplaza en horizontal— y 52 px/h en el día, hora de destino ajustada a 5 min). Un bloque mide como mínimo 20 px (su icono de resultado entero y centrado): empieza a su hora exacta y el mínimo crece hacia la derecha; el nombre de la tarea va dentro solo desde 56 px (si no, en la descripción emergente y en el `aria-label`), y las sub-filas se calculan con ese ancho dibujado, así que dos copias cortas que se tocarían por él se apilan como un solape real y nunca se tapan.

## 15. Contrato IPC (Tauri)

- **Commands**: un comando IPC por comando o consulta CQRS, que solo deserializa, despacha y mapea el error a `IpcError { code, message_key, details }`.

```rust
#[tauri::command] #[specta::specta]
async fn run_plan_now(state: State<'_, AppState>, plan_id: PlanId) -> Result<RunId, IpcError> {
    state.commands.dispatch(RunPlanNow { plan_id, trigger: RunTrigger::Manual }).await.map_err(Into::into)
}
```

- **Eventos** (backend → UI):

| Evento | Payload | Frecuencia |
|---|---|---|
| `run://progress` | `RunProgress[]` (en Preparando, además `step`, `foundBytes` y `foundDirs`, §10.4) | ≤ 10 Hz, solo con ejecuciones activas |
| `run://state` | `{ run_id, plan_id, server_id, state, phase? }` | en cada transición |
| `restore://progress` · `restore://state` | progreso por elemento y transiciones del trabajo (`RestoreJob`) | ≤ 10 Hz / en cada transición |
| `server://health` | `{ server_id, health }` | en cada cambio |
| `destination://status` | `{ destination_id, status, free?, used_by_arka?, pending }` | en cada cambio / cada 60 s |
| `destination://progress` | `DeliveryProgress[]` | ≤ 10 Hz, solo con entregas del sincronizador en curso (las de una ejecución van en `run://progress`) |
| `transfer://progress` | `TransferProgressDto[]` (`transferId`, origen, destino, estado, versiones y bytes hechos, velocidad, ETA, fichero actual) | ≤ 10 Hz, solo con transferencias entre destinos en curso (§6.11.2); sus dos líneas reciben además muestras en `destination://progress` |
| `readmodel://invalidated` | `{ keys: QueryKey[] }` | tras cada proyección; las ráfagas se agrupan en una ventana de 150 ms |
| `app://notification` | `{ kind, level, title, body, target? }` (texto ya en español; `target` = `run` \| `restore` \| `version` \| `server` \| `settings`) | puntual (§10.8) |
| `app://navigate` | `{ target }` | al hacer clic en una notificación del sistema |
| `update://status` | `UpdateStatusDto` (fase, versión disponible, bytes, error) | en cada cambio; ≤ 10 Hz durante la descarga (§16.3) |
| `containers://metrics` | `{ server_id, sampled_at, containers: ContainerMetrics[] }` | ≤ 1 cada 2 s por servidor, solo con servidores mirados y monitorización activa |
| `containers://connection` | `{ server_id, status: off \| connecting \| live \| idle \| unreachable, reason? }` | en cada cambio |
| `files://transfers` | `FsTransferDto[]` (la cola entera del explorador de ficheros) | ≤ 5 Hz, cuando cambia |
| `explorer://progress` | `ExplorerProgress[]` (`explorerId`, estado, tabla actual, tablas y filas hechas, bytes leídos y filas por tabla) | ≤ 10 Hz mientras una conversión avanza, y una vez más con su estado final (§14.13) |

- **Apariencia** (§6.10.1): `setServerAppearance(serverId, appearance)`, `setServerGroupAppearance(groupId, appearance)` (`AppearanceDto { color: IdentityColorDto | null, icon: IconRefDto | null }`; `null` hereda), `uploadImage(dataBase64) → UploadedImageDto { id, size, bytes }` y el protocolo `arka-image://` para leer las imágenes (no hay comando `getImage`). `createServerGroup(name, color?)` recibe un `IdentityColorDto`; `recolorServerGroup` ya no existe.

- **Ficheros de exclusión** (§6.3.2): `write_ignore_file(input)` → `FsSaveOutcomeDto`; `preview_file_selection` acepta `respectArkaignore`/`respectGitignore` y devuelve lo excluido con su regla; `SourceInput::Files` lleva `respectArkaignore` (por defecto `true`) y `respectGitignore` (por defecto `false`). Guardar un `.arkaignore` invalida `fileSelection`, `browse` y la carpeta del explorador.
- **Terminal** (§14.11): la salida de cada sesión viaja por un `Channel<ArrayBuffer>` binario de Tauri (no es un evento JSON) y su final por un segundo canal; la entrada y el tamaño suben con `write_terminal` y `resize_terminal`.
- **Telemetría de contenedores**: `set_container_watch(server_ids)` indica al monitor qué servidores está mirando la UI (§10.5). No es un comando CQRS ni deja rastro en el registro. `get_container_metrics(server_id)` devuelve la ventana de 10 min en memoria (para pintar los *sparklines* al entrar). Las transiciones de estado de los contenedores llegan como `readmodel://invalidated` (clave `containers`) igual que el resto del dominio.
- **Contenedores** (comandos y consultas): `get_container_map`, `preview_group_membership`, `get_container_detail`, `create_container_group`, `rename_container_group`, `change_container_group_appearance`, `reorder_container_groups`, `set_container_group_selectors`, `move_container_to_group`, `delete_container_group`, `set_container_monitoring`, `set_container_monitoring_paused` y, en la fase 3, `run_container_action`, `open_container_logs` (dos canales de Tauri: los trozos `{ stream, text }` y el final `{ reason: finished | closed | error }`, como la terminal), `close_container_logs`, `get_container_metrics_history`, `list_container_databases`, `set_container_db_credentials` y `list_docker_volumes`. `containers://connection` lleva además `engine` (versión, CPU y memoria del host, y si va por la CLI).
- **Preferencias de interfaz** (§14.3 "Disposición personal"): `get_ui_preferences(key) → string | null` y `set_ui_preferences(key, value | null)`. Sin invalidaciones: la UI lee una vez por modo y después es la dueña del documento.
- **Segundo plano** (§14.15): `get_tray_status`, `pause_schedule(until?)`, `resume_schedule`, `run_all_plans_now`, `open_main_window(target?)`, `resize_tray_panel(height)` (px lógicos) y `hide_tray_panel`. La clave invalidada es `tray` (con `activity` al pausar o reanudar).
- **Transferencias y espacio máximo** (§6.11.2, §6.11.3): `transfer_destination`, `resume_destination_transfer`, `cancel_destination_transfer`, `preview_destination_transfer`, `get_destination_transfer`, `list_destination_transfers`, `set_destination_quota(destinationId, quota?)` y `preview_destination_quota`. La clave invalidada es `transfers` (con `destinations`, `plans` y `versions` al acabar); el error `transfer_busy` dice que otra transferencia usa uno de los destinos.
- **Cifrado, recuperación y velocidad** (§6.11.1, §16.1, §16.2): `prepare_destination_encryption`, `enable_destination_encryption(destinationId, password, recoveryKey, remember, previousPassword?)`, `change_destination_password(destinationId, currentPassword?, recoveryKey?, newPassword, remember)`, `rotate_destination_key(destinationId, password, recoveryKey)`, `disable_destination_encryption`, `unlock_destination(destinationId, password?, recoveryKey?, remember)`, `lock_destination`, `get_destination_advice(planId?, sizeBytes?)`, `detect_recovery_sources`, `open_recovery_source(destinationId? | volumeUuid + root, kind?, password?, recoveryKey?, remember)` y `get_recovery_snapshot(destinationId)`; `test_destination` acepta `measure` y `transfer_destination` `allowDecrypt`. Las contraseñas solo cruzan la IPC hacia el backend (que las envuelve en `SecretString`), salvo la contraseña aleatoria de los secretos de una instantánea, que `get_recovery_snapshot` devuelve para la importación.
- **Pruebas de restauración** (§10.11): `start_drill(versionId)` → id, `cancel_drill(drillId)`, `get_drill_status`, `list_drills(query)`, `get_drill_settings`, `update_drill_settings(input)` y `set_plan_drill(input)`. La clave invalidada es `drills` (al encolar, cambiar de fase o terminar una prueba, y al cambiar los ajustes); `VersionDrilled` invalida además `versions`, `plan`, `daily` y `activity`. La alerta `drillFailed` es un tipo más del centro de notificaciones.
- **Gráficas**: `get_plan_stats(planId, range)` y `get_storage_growth(destinationId?, range)` (`range`: `days30` | `days90` | `year`). Claves invalidadas: `planStats` y `storageGrowth`.
- **SQLite**: `browse_source` acepta `sqliteFile` (las tablas de un fichero de un acceso `local` o `sftp`); `SourceInput::Database` y `RestoreTargetInput::Database` aceptan `file`.
- **Espacio y centro de notificaciones** (§10.9, §10.10): `get_space_overview(subject?)`, `set_space_watch(subject, enabled, policy?)`, `check_space_now(subject)`, `list_alerts(filter, page)`, `get_alert_summary`, `mark_alerts_read(alertIds?)`, `resolve_alert(alertId)` y `clear_resolved_alerts`. Las claves invalidadas son `space` y `alerts`; `app://notification` y `app://navigate` pueden llevar `target = { kind: 'alert', alertId }`, y el error `server_busy` dice que una copia o una restauración tiene la plaza del servidor.

- **Copias incrementales y ancho de banda** (ADR-013): `get_dedup_repository(destinationId)`, `preview_prune(destinationId)`, `prune_destination(destinationId, repack?)`, `cancel_prune(destinationId)`, `check_dedup_repository(destinationId, readData)`, `repair_dedup_repository(destinationId)`, `start_fresh_dedup_key`, `request_full_read(planId)`, `export_version_as_zip(versionId, folder)` (y `pick_export_folder`), `get_bandwidth`, `set_global_bandwidth(policy?)`, `set_destination_bandwidth(destinationId, policy?)` y `set_server_bandwidth(serverId, policy?, applyToDatabases)`. `PlanOptionsInput` gana `format` (`zip` | `dedup`) y `fullReadEveryDays`; `VersionDto`, `bytesNew`, `logicalBytes` y `format`; `DestinationDto`, `physicalBytes`, `logicalBytes` y `garbageBytes`. *Implementado* (issue #39): `VersionDto` lleva `format` y `dedup` (`DedupStatsDto`) en vez de `bytesNew`/`logicalBytes`; `ResourceNodeDto` y `PlanSummaryDto`, `format`; `VersionReportDto`, `dedup`; y el espacio físico y lógico no va en `DestinationDto` (pide leer el repositorio) sino en `get_dedup_repository(destinationId)` → `DedupRepositoryDto | null`, bajo la clave `['destinations', 'dedup', id]`. `run://progress` añade `bytesRead`, `bytesNew`, `bytesReused`, `bytesUploaded`, `filesRead`, `filesReused` y `chunksNew`; todas las muestras de progreso, `limitBps`. `destination://progress` lleva `phase: "deliver" | "prune"`. Claves invalidadas: `dedup` (con `destinations` y `versions` al compactar) y `bandwidth`. Errores: `repository_in_use`, `dedup_key_missing`, `repository_format`.

- En el frontend, `ui/src/lib/ipc.ts` expone hooks (`useSchematic()`, `useRunPlanNow()`…) y un único `useBackendEvents()` en la raíz que reparte los eventos a zustand y react-query.

---

## 16. Seguridad

- **Secretos** en el almacén del sistema (`keyring`): el llavero de macOS, el Administrador de credenciales de Windows (credencial genérica `<referencia>.Arka`, hasta 1280 caracteres: solo contraseñas y frases de paso) o, en Linux, el Secret Service del escritorio (GNOME Keyring, KWallet) por D-Bus, que persiste tras reiniciar (el *keyring* del kernel solo duraría la sesión). En SQLite solo se guarda `SecretRef`. En memoria van en `secrecy::SecretString`.
- **Un solo aviso del llavero (macOS)**: macOS pide permiso una vez por **elemento** del llavero y firma de la app. Para no pedirlo una vez por contraseña, en macOS `VaultSecretStore` guarda todos los secretos en un único elemento (`Arka` / `arka-secrets-v1`, JSON con `{version, secrets}`) y los mantiene en memoria; los elementos individuales de versiones anteriores se leen y copian al vault la primera vez que se necesitan, y dejan de usarse. En Windows y Linux se mantiene un elemento por secreto: esos almacenes no preguntan por elemento. El indicador «contraseña recordada» de un destino usa `SecretStore::exists`, que en macOS consulta solo los **atributos** del elemento (sin leer su secreto), así que listar destinos no abre ningún aviso. Escribir y borrar en macOS usan `SecItemAdd`/`SecItemUpdate` y `SecItemDelete` (`secrets/keychain.rs`), **sin leer antes el secreto**: el crate `keyring` lo leía con `SecKeychainFindGenericPassword` antes de modificar o borrar, así que cada escritura del vault (una contraseña recordada, un secreto migrado) eran dos avisos más para una app que el elemento aún no reconoce (tras actualizar, o tras «Permitir» en vez de «Permitir siempre»). Si el vault no se puede leer (el usuario deniega o cierra el aviso, o el llavero está bloqueado), las **lecturas** no vuelven a pedirlo durante 5 min (`DEFAULT_LOAD_BACKOFF`, para todo el vault y no por secreto: al arrancar se leen muchos secretos distintos y cada uno abría su aviso); una escritura, que es una acción del usuario, lo intenta siempre.
- **Una lectura del llavero por sesión**: `CachingSecretStore` (decorador del puerto `SecretStore`, cableado en `wiring.rs`) lee cada `SecretRef` del almacén del sistema como mucho una vez por proceso, con una sola lectura aunque varias lleguen a la vez; `put` y `delete` mantienen la caché. Un error (acceso denegado, llavero bloqueado) no se guarda como definitivo: se recuerda 30 s para no repetir el aviso del sistema en bucle y después se reintenta. Así macOS no pide la contraseña del llavero en cada comprobación de salud, de espacio o de copia.
- **SFTP**: TOFU con la huella mostrada en la UI; si la huella cambia, se bloquea la tarea y se muestra una alerta roja en el nodo.
- **Primera conexión (TOFU, como OpenSSH)**: ninguna conexión envía credenciales a una clave que nadie ha confirmado. Sin huella guardada, también «Probar acceso» (SFTP, Docker por SSH, túneles SSH de MySQL/PostgreSQL/MongoDB, destinos SFTP) **corta tras el intercambio de claves**, sin autenticarse (`EngineError::HostKeyUnconfirmed`), y devuelve la huella; en FTPS y en las BD, el *handshake* TLS rechaza un certificado sin CA pública ni huella confirmada antes de `USER`/`PASS` o del inicio de sesión (`UntrustedCertificate`). La prueba responde `authenticated: false` con la huella (`AccessTestReport::unconfirmed`); el usuario la confirma (`TrustHostKey`) y la UI **vuelve a probar sola**, ya autenticando. Con clave privada o agente el flujo es el mismo. Las demás rutas (copias, salud, terminal, git, espacio, contenedores, destinos) ya exigían la huella confirmada.
- **FTP sin TLS**: se permite con aviso; la línea muestra un candado abierto con un punto ámbar y el editor lo advierte.
- **FTPS**: un certificado de una autoridad pública vale; uno autofirmado o de una CA privada se confirma por su huella SHA-256 (TOFU, el mismo diálogo que SSH) y un cambio bloquea las copias (`HostKeyMismatch`). La salud nunca envía credenciales a un certificado sin confirmar.
- **Túnel SSH para BD**: la misma verificación TOFU de la huella que SFTP, autenticación por contraseña o clave, un puerto efímero en `127.0.0.1` por operación y cierre al terminar.
- **Docker**: acceder al socket equivale a `root` en el servidor, y el asistente lo advierte. El monitor solo usa una lista blanca de endpoints `GET` (ADR-010) y nunca lee variables de entorno. Las **acciones** de la fase 3 (reiniciar, parar, arrancar, logs) usan **otra lista blanca** y otro cliente, siempre confirmadas por el usuario, con la monitorización activa y auditadas; los logs nunca se guardan. Las copias de **BD en contenedores** usan guiones fijos de `docker exec` con las credenciales que da el usuario (llavero) y nunca el entorno del contenedor; un nombre de BD o de tabla de MySQL que empieza por `-` se rechaza (las herramientas lo leerían como una opción) y en PostgreSQL la BD va como *conninfo* (`--dbname=dbname='…'`), así que un nombre con `=` no es una cadena de conexión. El acceso SSH de Docker usa la misma verificación TOFU de la huella que SFTP. Con la monitorización en `Off` o en pausa, **no se abre ninguna conexión**.
- **TLS en BD**: `Disabled | Preferred | Required | VerifyIdentity` (por defecto `Preferred`).
  - **Fijación del certificado (TOFU)**: con `Preferred` o `Required` y sin túnel, el certificado se fija por su SHA-256 como el de FTPS (`Access::{MySql, Postgres, Mongo}.certificate`). Los controladores (`mysql_async`, `pg_dump`/`psql`, `mongodump`) no admiten un verificador propio, así que la conexión pasa por un **proxy de fijación** en un puerto efímero de `127.0.0.1` (`arka_engines::tls_pin`): cada conexión del controlador llega al servidor por una sesión TLS que el proxy verifica (CA pública o certificado fijado; otro es `HostKeyMismatch`, uno desconocido `UntrustedCertificate`), y antes de escuchar hace una comprobación propia, así que el error llega antes de enviar credenciales. MongoDB habla TLS desde el primer byte; PostgreSQL pide TLS con su `SSLRequest`: el proxy lo envía al servidor y además responde al `SSLRequest` del controlador y termina su TLS con el certificado desechable (`sslmode=require`, `PGCHANNELBINDING=disable`, `PGGSSENCMODE=disable`), porque un servidor que ve TLS ofrece `SCRAM-SHA-256-PLUS` y libpq lo rechaza en una conexión que cree en claro; sin *channel binding* (que se ataría al certificado del proxy) usa `SCRAM-SHA-256`, y `sqlx` (inspección y salud) nunca usa *channel binding*; MySQL negocia `CLIENT_SSL` dentro de su saludo: el proxy reenvía el saludo y el `SSLRequest` del controlador y termina el TLS del controlador con el mismo certificado desechable generado en memoria (`rcgen`), para que `caching_sha2_password` siga viendo una conexión segura.
  - **Con el certificado fijado**, `Preferred` nunca vuelve a texto plano (un servidor que deja de ofrecer TLS es un error) y el candado está verificado. **Sin fijar** (accesos anteriores a esta versión), las copias, la salud y el resto de operaciones conectan como antes (`Required`: TLS sin verificar; `Preferred`: TLS si se ofrece, si no en claro) para no romper nada de golpe, y el candado lo dice («sin verificar» o abierto); la primera «Probar acceso» con TLS pide confirmar la huella y desde entonces se verifica. En la prueba, un `Preferred` cuyo servidor no ofrece TLS falla (`Tls`) en vez de enviar la contraseña en claro: si es lo esperado, se elige «No» y la línea se marca como abierta. Un certificado de una CA pública también se puede fijar (sigue valiendo al renovarse). Cambiar el host del servidor, el puerto, poner un túnel o pasar a `Disabled`/`VerifyIdentity` olvida el certificado fijado.
  - **A través de un túnel SSH** no se fija el certificado: el camino lo protege la huella confirmada del túnel (el candado es «Túnel SSH», verificado).
  - **Limitación de PostgreSQL**: `VerifyIdentity` usa `sslmode=verify-full` con las raíces del sistema (`PGSSLROOTCERT=system`, libpq ≥ 16); un `pg_dump` anterior no conoce `system` y usa su almacén por defecto. La fijación del certificado sí funciona con cualquier versión, porque la hace el proxy.
- **Cifrado por destino** (fase 2): con contraseña y `age`; ver §16.1.
- **Credenciales de destinos**: contraseñas de SFTP, FTP, WebDAV y SMB y claves de S3/R2 en el llavero (`SecretRef`). Drive, Dropbox y OneDrive usan OAuth 2 con PKCE y redirección a `127.0.0.1`; el *refresh token* va al llavero y se pide el alcance mínimo (en Drive, `drive.file`: Arka solo ve lo que crea). Los destinos SFTP usan la misma verificación TOFU de la huella.
- **Git y comandos remotos**: los comandos se ejecutan con programa y argumentos separados (nunca con una cadena pasada a un shell) y con entorno fijo; las rutas y nombres de rama se validan (sin `..`, sin opciones que empiecen por `-`). Las operaciones destructivas piden confirmación escrita, ofrecen copia previa y quedan en la auditoría. Arka no pide ni guarda credenciales de los remotos Git.
- **Terminal**: sesiones solo hacia servidores ya verificados por TOFU (una huella sin confirmar no conecta: se confirma probando el acceso); no se graba su contenido ni se escribe en los logs (solo tamaños, ids y resultados).
- **Explorador de ficheros**: validación de rutas (sin `..` fuera de lo que el usuario navega, nombres sin caracteres de control), escritura atómica, eliminación siempre confirmada y auditada, y el contenido de los ficheros nunca va a los logs.
- **Logs**: todo lo que se escribe (la consola, `arka.log` y el log de cada ejecución) pasa por `logging::redact` (`app/src/logging.rs`): el valor de un `nombre=valor` o `nombre: valor` cuyo nombre es de secreto (`password`, `passwd`, `passphrase`, `secret`, `token`, `credential`, `pwd`, `pass`, `api_key`, `auth`… y sus variantes como `PGPASSWORD`, `MYSQL_PWD`, `--password=`, también entre comillas o en JSON; no `secret_ref` ni `key_id`), la contraseña de `esquema://usuario:contraseña@host` y el *token* de `Bearer …` / `Basic …` se escriben como `***`. Es una red de seguridad: los secretos siguen sin pasarse a los logs a propósito.
- **Copias incrementales** (§16.4): todo lo de `.arka/dedup/` va cifrado en los destinos que cifran; la clave de deduplicación vive en el llavero y, cifrada, en esos destinos, nunca en claro en uno; los ids de los fragmentos son HMAC con esa clave, no el SHA-256 del contenido. La clave y los ids nunca van a los logs.
- **Tauri**: *capabilities* mínimas, CSP estricta y acceso al FS solo a las raíces de los destinos de volumen, al staging y a los logs. Los comandos propios de Arka pasan por la ACL de Tauri: `app/build.rs` declara un `AppManifest` con todos los comandos de `collect_commands!` (`allow-<comando>`) y genera el conjunto `main-window` (todos), que es lo que recibe la ventana principal (`capabilities/main.json`); el panel rápido de la bandeja (`capabilities/tray-panel.json`) solo recibe los diez que usa (§14.15).
- **Destinos de volumen y staging** con permisos `0700`. La UI avisa si un pendrive, un disco externo o un destino en la nube guarda copias sin cifrar.

### 16.1 Cifrado con contraseña por destino

Detalle en ADR-011 §7. Formato [`age`](https://age-encryption.org), en *streaming*:

1. Al activar el cifrado en un destino, Arka genera una **identidad X25519** y la guarda **cifrada con la contraseña** (scrypt) dentro del destino, en `.arka-keys/identity.age`. La clave pública se guarda en `arka.db` y en `.arka-repository.json`.
2. Cada versión se cifra con la **clave pública** al entregarla (`.zip.age`): las copias programadas **no necesitan la contraseña**, y el Mac no guarda nada que permita descifrarlas.
3. Restaurar, la verificación profunda y reconstruir el contenido piden la contraseña. "Recordar en el llavero" es opcional y está desactivado por defecto.
4. Cambiar la contraseña solo vuelve a cifrar `identity.age`; las versiones no se tocan. Rotar la clave crea una identidad nueva para las versiones siguientes.
5. Se puede recuperar **sin Arka** con la CLI `age`; la hoja de recuperación imprimible explica cómo.
6. El `.sha256` es del fichero cifrado, así que la verificación periódica (RF-22) no necesita la contraseña.
7. **Contraseña perdida = copias perdidas.** El asistente lo avisa, pide la contraseña dos veces, exige una fortaleza mínima y ofrece la hoja de recuperación.
8. En un destino cifrado siguen a la vista la estructura de carpetas (`<servidor>/<tarea>/`), las fechas de las versiones y su tamaño aproximado.
9. El staging de este Mac contiene la versión en claro durante la ejecución (con permisos `0700`) y se borra siempre en `Cleanup`.
10. **Clave de recuperación**: al activar el cifrado, Arka genera además una **clave de recuperación** aleatoria (24 palabras, 256 bits) que el usuario imprime o guarda en su gestor de contraseñas. La identidad se guarda **dos veces** en el destino: `identity.age`, cifrada con la contraseña, e `identity.recovery.age`, cifrada con la clave de recuperación. Con cualquiera de las dos se recuperan las copias. Si se olvida la contraseña, la clave de recuperación permite fijar una nueva. Perder las dos = copias perdidas.

**Detalle de lo implementado**

- **Dónde**: todo lo propio de Arka en un destino vive en `.arka/` (se unifica lo que el punto 1 llamaba `.arka-keys/` con §16.2): `.arka/keys/identity.age`, `.arka/keys/identity.recovery.age` y `.arka/keys/recipients.txt` (las claves públicas como fichero de destinatarios de `age`, la actual primero: `age -R recipients.txt`). El marcador `.arka-repository.json` no cambia: se escribe una sola vez y no lleva la clave pública (la tiene `recipients.txt`). Escritura atómica (temporal → *rename*) con el puerto `DestinationStore::{read_meta, write_meta}` (volúmenes, SFTP y FTP).
- **Comandos**: `EnableDestinationEncryption(destination, password, recoveryKey, remember, previousPassword?)`, `ChangeDestinationPassword(destination, currentPassword? | recoveryKey?, newPassword, remember)`, `RotateDestinationKey(destination, password, recoveryKey)`, `DisableDestinationEncryption(destination)`, `UnlockDestination(destination, password? | recoveryKey?, remember)` y `LockDestination(destination)`. **Consulta** `PrepareDestinationEncryption` → las 24 palabras y los mínimos de la contraseña. Errores: `wrong_password`, `invalid_recovery_key`, `destination_locked` (detalles = id del destino), `encryption_keys_missing` y `decrypt_not_confirmed`.
- **Quién pide la contraseña**: `StartRestore` y `OpenDataExplorer` comprueban antes de encolar que la versión se puede leer (una copia en claro, o una cifrada con su destino desbloqueado) y si no responden `destination_locked`; la restauración (`Fetching`), el explorador, "Versiones en las copias" y el lector de índices leen a través del `CatalogReadStore`, que descifra en una carpeta privada (`<staging>/decrypted`, que se vacía al arrancar) y borra el fichero al soltar el lector. La verificación periódica comprueba el SHA-256 del fichero cifrado y no toca su índice: **no** pide la contraseña. El sincronizador entrega una copia pendiente cuyo principal está cifrado solo si ese principal está desbloqueado (o recuerda su contraseña); si no, la copia sigue pendiente (y abre la alerta de copias pendientes a los 3 días).

### 16.2 Reinstalar Arka o abrirla en otro equipo

**Objetivo**: con solo el disco (o el destino remoto) donde están las copias y **una contraseña**, se recupera todo, en otro equipo o tras borrar la app.

1. **Todo lo necesario viaja con las copias.** Cada destino guarda, además de las versiones, una carpeta `.arka/`:
   - `repository.json`: el id del repositorio y la clave pública;
   - `keys/identity.age` y `keys/identity.recovery.age`: la identidad privada, cifrada (§16.1);
   - `config/arka-config.xml`: una **instantánea automática de la configuración** (el mismo formato que la exportación de §9.5: grupos, servidores, apariencia, destinos, tareas con sus destinos, scripts y condiciones, y ajustes), actualizada tras cada cambio de configuración y tras cada copia. En un destino cifrado, la instantánea va cifrada con su clave pública (`arka-config.xml.age`) e **incluye las contraseñas de los servidores**. Se cifra con la clave pública, así que las copias programadas no necesitan la contraseña. En un destino sin cifrar la instantánea **nunca** incluye secretos.
   - Las propias versiones, con su `manifest.json` y su `.sha256`, para reconstruir el registro (RF-25).
2. **Asistente "Recuperar Arka"**: en el primer arranque (o desde Ajustes) se ofrece *Empezar de cero* o *Recuperar desde mis copias*:
   1. Elegir dónde están: un disco o carpeta (se detectan solos los volúmenes con `.arka/`) o un destino remoto (SFTP, S3…, con sus credenciales).
   2. Si el destino está cifrado: **pedir la contraseña** (o la clave de recuperación). Se descifra la identidad en memoria.
   3. Vista previa: "Se recuperarán 3 grupos, 12 servidores, 18 tareas y 1.240 versiones (última copia: hoy 03:15)".
   4. Se importa la configuración (§9.5) **con las contraseñas** si venían cifradas, se reconstruye el registro escaneando las versiones y se dejan las tareas **en pausa** hasta que el usuario revise y pulse "Reanudar todo".
   5. Las huellas SSH se vuelven a comprobar en la primera conexión (TOFU).
3. **Dónde vive cada secreto en el equipo**: las contraseñas de los servidores y de los destinos siguen en el almacén del sistema (llavero o Administrador de credenciales). La contraseña del cifrado **no se guarda** por defecto ("Recordar en el llavero" es opcional): se pide al restaurar o al recuperar.
4. **Sin Arka**: con la CLI `age` y la contraseña (o la clave de recuperación) se descifra la identidad, después cualquier versión y la instantánea de la configuración. La hoja de recuperación imprimible explica los pasos.
5. **Cifrado opcional y desactivado por defecto** en todos los destinos. El asistente lo ofrece de forma visible, explicando la clave de recuperación. Si un pendrive, un disco externo, un NAS o la nube guardan copias sin cifrar, Arka muestra un aviso discreto (que se puede descartar). En *Este Mac* avisa si el disco del sistema no está cifrado con FileVault o BitLocker.

**Detalle de lo implementado**

- **Instantáneas** (`application::storage::snapshot::ConfigSnapshots`, refrescadas por `snapshot_runtime` 60 s después de arrancar y 20 s después del último cambio de configuración o de una copia correcta): en un destino en claro, `.arka/config/arka-config.xml` sin secretos; en uno cifrado, `.arka/config/arka-config.xml.age` (la exportación de §9.5 **con** secretos, sellados con una contraseña aleatoria) y `.arka/config/config-password.age` (esa contraseña), los dos cifrados con la clave pública del destino. Además `.arka/catalog.json` en todos: ids, tamaños y huellas de las versiones que guarda (sin nombres ni secretos), porque el manifiesto y el índice de una copia cifrada están dentro del cifrado. Un destino cuyo `catalog.json` lista versiones que este Arka no conoce es de **otro** Arka (se está recuperando): sus instantáneas no se sobrescriben hasta que `RebuildCatalog` las incorpora. Al cifrar, se borra la instantánea en claro anterior.
- **MAC de las instantáneas** (formato de `docs/format/arka-dedup-1.md` §3.1): la clave pública está en claro en el destino, así que cualquiera que pueda escribir en él podría sellarle una configuración suya (con servidores que él controla). Cada fichero sellado lleva al lado su `.mac` (`config/arka-config.xml.age.mac`, `config/config-password.age.mac`; también `.arka/dedup/key.age.mac`, §16.4): un HMAC-SHA256 con una clave derivada de la **identidad**. Arka escribe las instantáneas sin la contraseña, así que guarda en el llavero (`arka/destination/<id>/meta-mac`) la clave MAC de la clave más nueva cada vez que tiene la identidad abierta (activar el cifrado, desbloquear, cambiar la contraseña, rotar). `GetRecoverySnapshot` comprueba el MAC con la identidad (vale cualquiera de sus claves): si no coincide responde `metadata_tampered` y no se usa; si falta (lo escribió un Arka anterior a la 0.3.2), se acepta con `unauthenticated: true` y el asistente avisa de que no se puede comprobar. No protege de que se vuelva a poner una instantánea **anterior** auténtica.
- **Reconstruir el registro**: el escáner de los volúmenes describe cada `.zip.age` con su entrada de `catalog.json` (`ScanOrigin::Catalog`, contenido sin detalle); un servidor SFTP/FTP con `catalog.json` no se recorre fichero a fichero: su `scan` es su catálogo (solo las entradas cuyo fichero existe). Sin catálogo, o con uno que no se puede leer, se recorre `<servidor>/<tarea>/<versión>.zip` como en los volúmenes (`RemoteDestinationStore::scan`, con la misma descripción de cada versión que el `VolumeScanner`): lee su `.sha256` (o calcula la huella del zip), y la describe con su índice de al lado o, sin él, con el `manifest.json` del zip; los ficheros que necesita los trae a una carpeta temporal privada que borra al terminar. Una copia cifrada sin entrada en el catálogo (issue #27) la describe el `DestinationsScanner`, que es quien tiene las claves (`DestinationKeys`), en cualquier destino (*Este Mac*, volúmenes, SFTP, FTP, S3 y WebDAV): con el destino desbloqueado (o con su contraseña recordada en el llavero) la descifra en `<staging>/decrypted/scan-<id>` (0700, se borra al terminar; en un volumen se lee en su sitio, si no se descarga antes), con su índice de al lado cifrado (`.index.sqlite.age`) si lo hay o, si no, el `.arka/index.sqlite` o el `manifest.json` del zip descifrado, y la describe como una en claro: la huella de la versión es la del zip en claro (descifrar el zip entero es inevitable: el índice no puede guardar la huella del zip que lo contiene) y la copia queda sellada con su tamaño y su huella cifrados y la clave **actual** del destino (como los árboles; una copia de una clave anterior se sigue abriendo, porque la identidad tiene todas). Con el destino bloqueado sigue saliendo como ilegible, pero marcada `locked` (`UnreadableFileDto.locked`, también los árboles `.tree.zst.age`): la vista previa dice que hay que desbloquear el destino y volver a reconstruir. Los árboles cifrados de un destino desbloqueado ya los describía el escaneo de los repositorios deduplicados.
- **Asistente "Recuperar desde mis copias"** (Ajustes y primer arranque): `DetectRecoverySources` (volúmenes montados con un repositorio en su raíz o dos niveles por debajo —`FsRepositoryFinder`—, más los destinos ya dados de alta: *Este Mac* y los servidores, que se añaden antes con el asistente de destinos) → `OpenRecoverySource(volume | destination, password? | recoveryKey?, remember)`, que da de alta el volumen como destino si hace falta, abre sus claves y, si cifraba en el Arka anterior, lo deja cifrando con las mismas claves → `GetRecoverySnapshot(destination)` (el XML y la contraseña de sus secretos, ya descifrados, y lo que dice su catálogo) → la vista previa e importación de siempre (`PreviewImport` / `ImportConfig`, las tareas entran en pausa) → `RebuildCatalog` → "Reanudar todo" (activa las tareas en pausa).

---

### 16.3 Actualizaciones automáticas

- Con el actualizador de Tauri (`tauri-plugin-updater`): Arka consulta al arrancar y cada 24 h el `latest.json` de la última release de GitHub, y si hay una versión nueva lo indica en la barra superior y en el panel rápido ("Arka 0.3.0 disponible · Novedades"). La descarga y la instalación las decide el usuario (o "Instalar siempre automáticamente" en Ajustes).
- **Firma propia del actualizador** (minisign, independiente de Apple y Microsoft): cada paquete se firma en la CI con una clave privada guardada como *secret* del repositorio; la app solo instala lo que verifica con la clave pública incrustada. Sin firma válida no se instala nada.
- **Nunca a mitad de una copia o restauración**: la instalación espera a que no haya trabajo en curso y reinicia Arka al terminar (con la misma pregunta que al salir, §14.15). Lo que se lance mientras se instala (en macOS y `.deb` puede tardar minutos) también termina antes de cerrar Arka.
- En macOS y Windows sin firma de código, el sistema puede volver a pedir permiso tras actualizar; las notas de la release lo explican.
- **Detalle de lo implementado** (`app/src/updates.rs`, `ui/src/features/updates`):
  - **Comprobación**: 15 s después de arrancar, cada 24 h (1 h si GitHub no respondió) y con "Buscar actualizaciones". Una versión nueva se anuncia en una píldora de la barra superior, en el panel rápido, en el menú de la bandeja ("Actualizar a Arka 0.7.0…") y, una sola vez por versión, con una notificación del sistema. Todo lleva a Ajustes → **Actualizaciones**: versión instalada, estado, "Novedades" (la página de la release), "Actualizar y reiniciar" e "Instalar siempre automáticamente".
  - **Instalación**: descarga (cancelable) → firma → espera a las copias y restauraciones (con la pregunta de "Salir"; el planificador se suspende y, si se cancela, continúa) → instala → espera a lo lanzado mientras tanto → cierre ordenado → reinicio en el mismo modo (con ventana o solo en la bandeja). En Windows la espera y el cierre van antes de instalar, porque el instalador termina el proceso. El arranque siguiente dice si se actualizó (notificación y actividad `app.updated`) o si no llegó a instalarse.
  - **Automática**: solo con la ventana cerrada, sin copias ni restauraciones en curso y sin terminales abiertas; la ventana y las terminales se vuelven a comprobar justo antes de instalar. No está disponible con el paquete `.deb`, porque el sistema pide la contraseña cada vez. Tras un fallo al comprobar o descargar espera a la siguiente comprobación. Una versión cuya instalación falló (o cuya firma no vale) o que se canceló queda anotada (`skipped`) y no se vuelve a instalar sola: sí a mano, y una versión posterior se instala con normalidad.
  - **Firma**: `requireSignedVersion` exige además que la firma cubra la versión anunciada, así que un `latest.json` manipulado no puede colar una versión antigua. La clave privada y su contraseña son los *secrets* `TAURI_SIGNING_PRIVATE_KEY` y `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`; la pública está en `app/tauri.conf.json`. **Si se pierde la privada, las apps instaladas ya no se pueden actualizar solas**: hay que guardar una copia fuera de GitHub.
  - **Publicación**: `release.yml` firma los paquetes (`app/tauri.updater.conf.json`, solo en la CI) y sube `latest.json`; si falta alguna firma, la release no se publica. Las versiones anteriores a esta función se actualizan a mano una última vez.
  - **Contrato**: `get_update_status`, `check_for_updates`, `install_update`, `cancel_update`, `set_automatic_updates`, `open_release_notes` y el evento `update://status`. El plugin no expone ningún comando a las ventanas. Una compilación de desarrollo comprueba, pero no instala.
- **Firma de la app en macOS**: la CI firma el `.app` con un certificado de firma de código **autofirmado** propio de Arka (secretos `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD` y `APPLE_SIGNING_IDENTITY`, que el flujo exporta solo si existen los tres; sin ellos se compila sin firmar). Sin notarización (no hay Apple ID): Gatekeeper sigue avisando de que el desarrollador no está identificado. Lo que se gana es una identidad estable: el llavero ata su lista de acceso a la firma, así que tras un **Permitir siempre** las versiones nuevas conservan el acceso en vez de contar como otra app.

### 16.4 Copias incrementales: cifrado, claves y recuperación sin Arka

> RF-66 y RF-68, ADR-013 puntos 4 y 8.

**Cifrado** (el de §16.1, sin cambios para el usuario):

- En un destino que cifra, paquetes, segmentos, árboles y `key.age` se cifran con su **clave pública** (`age`, en *streaming*): **las copias programadas siguen sin necesitar la contraseña**. `repo.json`, `RECOVERY.md`, `locks/` y `tools/` van en claro y no dicen nada del contenido.
- **Clave de deduplicación** (`DedupKey`): 32 bytes aleatorios **por instalación**, en el llavero (`arka/dedup/key`), con la que se calculan los ids de los fragmentos (HMAC-SHA256) y los cortes (tabla *gear*), derivadas con HKDF-SHA256 (§12.4 y el formato). No permite descifrar nada. Se escribe cifrada en `.arka/dedup/key.age` de cada destino que cifra (todas sus épocas), con su MAC al lado (`key.age.mac`, §16.2: un `key.age` que no coincide con su MAC se rechaza, uno sin MAC se acepta con aviso), y **nunca** en claro en un destino; la instantánea de la configuración (§16.2) no la lleva (va en `key.age`). Una por instalación y no por destino para que las copias y transferencias comparen ids sin releer nada. Una copia programada no necesita la contraseña aunque se pierda la caché local (equipo nuevo, «Recuperar Arka», una caché borrada): `.arka/key-age.epochs` (en claro, junto a `catalog.json`) repite las épocas de `key.age` y la clave del destino, firmado con un HMAC de la clave de deduplicación, que se comprueba sin la identidad del destino; si la marca falta o no cuadra, los segmentos legibles que nombran paquetes de la época lo demuestran también (una escritura solo nombra un paquete después de dejar su clave en `key.age`). La marca de la caché (`key_age`) solo ahorra leerlo.
- **Qué se ve sin la contraseña**: el número de paquetes y su tamaño, el tamaño de segmentos y árboles (proporcional al número de ficheros), las fechas, los nombres de servidor y tarea (como hoy) y cuántos bytes nuevos dejó cada copia. **No** se ven ids, tamaños de fragmentos ni nombres o tamaños de ficheros. Un id visible tampoco delataría el contenido: es un HMAC con una clave que el destino no tiene en claro.
- **Necesitan el destino desbloqueado** (como desde 2B-crypt): restaurar, la prueba de restauración, rehacer paquetes al compactar, la comprobación profunda de fragmentos, reconstruir la caché del índice y entregar o transferir **desde** él. **No** lo necesitan: copiar, borrar versiones, borrar paquetes enteros, la verificación de paquetes y árboles (su SHA-256 es del fichero cifrado).
- **Sin la clave en el llavero** (equipo nuevo, llavero borrado): al desbloquear un destino que cifra, Arka lee su `key.age` y la vuelve al llavero (`DedupKeys::adopt_from`); "Recuperar Arka" lo hace solo. Mientras no la haya, las tareas incrementales fallan en `Preparing` con `Permanent(DedupKeyMissing)` y una alerta: "Desbloquea *R2 offsite* una vez para continuar las copias incrementales", o "Empezar con una clave nueva" (`StartFreshDedupKey`) si solo hay destinos sin cifrar o se perdió la contraseña: es una **época** nueva, todo lo anterior sigue restaurable y la siguiente copia de cada tarea incremental es completa una vez (los fragmentos de épocas distintas no se deduplican entre sí; la compactación recoge los antiguos cuando la retención borra sus versiones).
- **Rotar la clave del destino** (§16.1) no afecta a la de deduplicación: los objetos nuevos se cifran para la clave nueva y `key.age` se vuelve a escribir para ella. Cambiar la contraseña no toca nada de `.arka/dedup/`.
- **Caché local** (§12.4): índices con ids y recuentos, sin nombres de ficheros, y el último árbol de cada tarea, que sí tiene nombres y tamaños; en la carpeta de caché del usuario con `0700`. Es lo mismo que ya está en claro en este equipo durante cada copia; lo protege el cifrado del disco del sistema (el aviso de FileVault o BitLocker de §16.2).

**Recuperar Arka** (§16.2): `OpenRecoverySource` también adopta `key.age`; la vista previa dice cuántas versiones son incrementales ("1 240 versiones, 310 de ellas incrementales"); `RebuildCatalog` reconoce los árboles y reconstruye la caché. Si solo hay destinos sin cifrar, el asistente avisa: "La próxima copia de cada tarea incremental será completa una vez". *Implementado* (issue #36, salvo la vista previa con el número de versiones incrementales y el aviso del asistente): detalle en §10.15.

**Recuperar sin Arka** (RF-68):

- **Formato abierto**: [`docs/format/arka-dedup-1.md`](format/arka-dedup-1.md), normativo, con vectores de prueba en `crates/dedup/tests/vectors/`. Se puede escribir un lector con zstd, SHA-256, HMAC, SQLite y, si cifra, `age`.
- **`arka-restore`** (crate `crates/restore-cli`, sobre `arka-dedup`; sin la app, sin red, sin dependencias del sistema más allá de libc): se publica en cada release de GitHub para macOS (universal), Windows x64 y Linux x64, junto a los instaladores (`release.yml` gana un trabajo que la compila). Lee repositorios en una carpeta de este equipo (uno remoto se descarga antes, por ejemplo con `rclone` o la CLI del proveedor):

| Orden | Qué hace |
|---|---|
| `arka-restore list <repo>` | servidores, tareas y versiones, con su modo (incremental o zip) y su tamaño |
| `arka-restore ls <repo> <versión> [ruta]` | el contenido de una versión incremental |
| `arka-restore restore <repo> <versión> <carpeta> [--include <glob>]…` | restaura todo o una selección, comprobando el SHA-256 de cada fichero |
| `arka-restore export-zip <repo> <versión> <fichero.zip>` | la versión como un zip normal (con `manifest.json` e índice) |
| `arka-restore check <repo> [--read-data] [--rebuild-index]` | comprueba paquetes y árboles; reconstruye el índice desde los paquetes |

  En un destino cifrado pide la contraseña (o las 24 palabras) y abre `.arka/keys/identity.age` (o `identity.recovery.age`) ella misma, o acepta `--identity <fichero>` con la identidad ya descifrada con `age -d`. Las versiones zip las lista y `restore` las copia (descifradas si hace falta) para abrirlas con cualquier programa. *Implementado* (issue #38) salvo `export-zip`: detalle abajo.
- **En cada repositorio deduplicado**: `.arka/dedup/RECOVERY.md` (en claro, español e inglés: qué es la carpeta, que los datos están deduplicados y, si cifra, cifrados; dónde descargar `arka-restore` en las releases del repositorio público de Arka, que **antes de ejecutar** la copia de `.arka/dedup/tools/` hay que comprobar su SHA-256 contra `SHA256SUMS.txt` de la release —cualquiera que escriba en el destino podría haberla cambiado—, y los cinco comandos) y, en los destinos de **volumen**, una copia de `arka-restore` para cada sistema en `.arka/dedup/tools/` (~5 MB cada una, de la misma versión de Arka; se actualiza al actualizar Arka; desactivable en el editor del destino). En los remotos no se copia (coste y tráfico): `RECOVERY.md` enlaza la descarga.
- **Hoja de recuperación** (§16.1): añade el párrafo "Copias incrementales" con los mismos pasos. El README del proyecto gana la sección "Recuperar copias incrementales sin Arka".
- **Exportar como zip** desde la app (`ExportVersionAsZip`): cualquier versión incremental como zip normal en una carpeta de este equipo, para llevarla a otro sitio o abrirla sin Arka. *Implementado* (issue #35): detalle en §10.15.

**Detalle de lo implementado (cifrado, issue #34)**

- **Cuándo se cifra**: el repositorio es cifrado o no **entero**, según `repo.json` (`encrypted`), que se decide al crearlo (el destino cifra o no en ese momento). Si después el destino deja de cifrar, o empieza a cifrar un repositorio creado en claro, las copias incrementales fallan con `Permanent(DedupEncryptionChanged)` y un mensaje accionable (volver a activar el cifrado o usar otro destino); leer y restaurar siguen funcionando. *Desviación*: no se convierte un repositorio de un modo al otro.
- **Qué se cifra y cómo** (`arka-dedup::crypto`, crate `age` sin opciones; en la infraestructura, `RepoCrypto` dentro del `Repo` abierto): paquetes (`.pack.age`), segmentos (`.idx.age`), árboles (`.tree.zst.age`) y `key.age`, cada uno un fichero `age` normal (cabecera X25519 y cuerpo STREAM) para la **clave pública actual** del destino; `repo.json`, `RECOVERY.md`, los candados y los `.sha256` van en claro. El nombre de un paquete es el SHA-256 del fichero cifrado; las posiciones de su tabla y del índice son del contenido descifrado (como dice el formato). El paquete se cifra en el *staging* después de verificarlo en claro (`<paquete>.age`) y se sube cifrado; el árbol, después de sellarlo con zstd.
- **Lectura de rangos** (el formato del ADR, sin cambios: paquete cifrado entero, bloques STREAM de 64 KiB): para leer un blob se descarga la cabecera del paquete (los primeros 4 KiB, o 64 KiB si tiene muchos destinatarios) y **solo los bloques de 64 KiB + 16 que lo contienen** (`Window::of`), y se descifran con el `StreamReader` de `age` sobre un lector disperso (`SparseReader`) que solo tiene esos bytes; en un volumen se lee en su sitio con `seek`. Para no obligar a `age` a leer el último bloque (lo hace al buscar justo un límite de bloque), la lectura empieza un byte antes. Ningún blob necesita el paquete entero; un bloque alterado falla (cada bloque lleva su etiqueta). `ChunkLocation` gana `pack_size` (el tamaño cifrado) para calcular la ventana sin un `stat`.
- **El registro**: la versión guarda el nombre y el SHA-256 del árbol **en claro** (`<versión>.tree.zst`), y la copia del principal queda sellada (`seal_copy` con la clave del destino), así que su fichero es `copy_file` → `.tree.zst.age` y su SHA-256 el del fichero cifrado (el de su `.sha256`): la verificación periódica no necesita la contraseña. `CommittedVersion` y `FoundTree` ganan `file`/`stored_sha256`/`key`. `DedupRepositories` acepta cualquiera de los dos nombres de un árbol.
- **Copiar sin contraseña**: escribir solo necesita la clave pública y la clave de deduplicación del llavero. El **último árbol de cada tarea** se guarda en claro en la caché local (`<caché>/dedup/<destino>/trees/<tarea>/`, `0700`, solo el último) para detectar cambios sin descifrar el del destino; si no está y el destino está bloqueado, la copia lee todos los ficheros (y no vuelve a guardar los fragmentos que el índice ya conoce). Los segmentos que este equipo escribe entran en su caché al escribirlos; uno ajeno y cifrado con el destino bloqueado se deja fuera de la caché (puede duplicar fragmentos, nunca perderlos) hasta que se desbloquee.
- **`key.age`** (`dedup::keyring`): JSON del formato §3 con todas las épocas, la más nueva primero. La primera copia lo escribe con la clave de esta instalación; los metadatos de la caché recuerdan qué épocas tiene y para qué clave del destino se cifró, así que las copias siguientes no lo leen. **Sin clave en el llavero**: si el repositorio ya tiene `key.age`, la clave más nueva vuelve al llavero (`KeychainDedupKeys::adopt`) en cuanto el destino está desbloqueado: con `UnlockDestination` y `OpenRecoverySource` (`DedupRepositories::adopt_key`) o en la propia copia; bloqueado, la copia falla con `Permanent(DedupKeyMissing)`: "Desbloquea *X* una vez para continuar las copias incrementales" (`DedupOpenError::KeyLocked`). Si no hay `key.age` (repositorio nuevo), se crea una clave. **Otra época** (esta instalación ya tenía otra clave): se añade a `key.age` (hace falta el destino desbloqueado una vez para leerlo) y sus fragmentos no se deduplican con los de la anterior. *Desviación*: si se pierde la caché local y el destino está bloqueado, se vuelve a pedir desbloquearlo una vez aunque `key.age` ya tenga la clave.
- **Rotar la clave del destino** (§16.1): lo nuevo se cifra para la clave nueva; lo anterior se sigue leyendo porque la identidad tiene todas las claves. `key.age` se vuelve a cifrar para la clave nueva en la siguiente copia con la identidad a mano (hasta entonces la antigua lo abre). Las comprobaciones de HMAC al leer y al rehacer paquetes usan las claves de **todas** las épocas de `key.age` si el destino está desbloqueado (y siempre la del llavero).
- **Leer** (restaurar, prueba de restauración, informe, "Versiones en las copias", explorador): `FormatVersionReader` ya no se salta los destinos cifrados; abre la copia sellada y, sin la identidad, responde `destination_locked` (nueva variante `ArchiveError::Locked`; `StartRestore` y `OpenDataExplorer` ya lo comprobaban antes con `ensure_readable`). El árbol se descifra en la carpeta temporal de la caché y se comprueba contra el SHA-256 del registro antes de confiar en él. El lector de índices abre el árbol cifrado a través del `CatalogReadStore`, que ya descifraba.
- **Compactación**: también en repositorios cifrados. Con el destino desbloqueado (o la contraseña recordada) rehace paquetes: los descarga y descifra en la carpeta temporal, escribe los nuevos en claro, los verifica y los cifra para la clave actual; el segmento consolidado se cifra con la clave pública. **Bloqueado**: solo borra paquetes enteros que ya no usa nadie (`can_rewrite = false`) y el resultado lo dice (`CompactionOutcome::locked`, con lo que quedaría por liberar en `deferred_bytes`). Un árbol cifrado que la caché no conoce, o un segmento cifrado que no pudo leer, detienen la compactación sin borrar nada (como antes).
- **`RebuildCatalog` y adopción**: los árboles `.tree.zst.age` se describen descifrándolos (destino desbloqueado): la versión con el nombre y el SHA-256 en claro y la copia sellada (`SealedScan`). Bloqueado, el árbol sale como ilegible ("desbloquea el destino") y la adopción no lo toca. *Desviación*: no se usa `.arka/catalog.json` para los árboles (no lleva las estadísticas de deduplicación); los escáneres de los destinos remotos ignoran sus entradas de árboles.
- **Ningún secreto en claro**: ni la clave de deduplicación ni la identidad van a `arka.db`, a los logs ni al destino en claro (`KeyFile` y `Opener` ocultan su contenido en `Debug`).
- **Pruebas**: `arka-dedup` (ida y vuelta, rangos en todos los límites de bloque con solo los bytes de la ventana, bloque alterado, cabecera); `crates/infrastructure/tests/dedup_encrypted.rs` (copiar bloqueado → leer tras desbloquear con contraseña y con clave de recuperación, en el sitio y por rangos sin descargar nunca un paquete entero; nada del destino contiene en claro nombres de ficheros ni contenido conocido; otro Arka sin clave en el llavero que la recupera al desbloquear y deduplica igual; rotación de la clave del destino; otra época de la clave de deduplicación; compactación bloqueada y desbloqueada; escaneo y adopción; todos los objetos se abren con el crate `age` y, si está instalada, con la CLI `age`; y, con `--ignored`, lo mismo sobre SFTP y MinIO); el *pipeline* (`an_encrypted_primary_keeps_the_tree_encrypted_and_its_copy_sealed`) y el e2e `app/tests/dedup_e2e.rs` (copias con *Este Mac* cifrado y bloqueado, verificación sin contraseña, restauración rechazada con `destination_locked` y, tras desbloquear, con los mismos SHA-256).

**Detalle de lo implementado (`arka-restore`, issue #38)**

- **Crate** `crates/restore-cli` (`arka-restore`: biblioteca `arka_restore` con `run(args, out) → código de salida` y el binario `arka-restore`). Depende solo de `arka-dedup`, `age`, `sha2`, `globset`, `tempfile`, `arka-time`, `getrandom` (todos ya en el árbol) y `rpassword` (leer la contraseña sin eco en los tres sistemas). Sin dominio, sin Tauri, sin `tokio` ni red: `app/tests/architecture.rs` lo comprueba (`arka_restore_knows_nothing_about_the_domain_nor_tauri`). Análisis de argumentos propio, mensajes y `--help` en español.
- **Órdenes**: `list <repo>` (servidores, tareas y versiones `<servidor>/<tarea>/<versión>` de las dos clases, con su tamaño y si están cifradas; sin contraseña), `ls <repo> <versión> [ruta]`, `restore <repo> <versión> <carpeta> [--include <patrón>]… [--overwrite]` y `check <repo> [--read-data] [--rebuild-index]`. `<repo>` es la raíz del destino (también vale su `.arka` o `.arka/dedup`); `<versión>` es la ruta que da `list` (con o sin sufijo) o solo el nombre si es único.
- **Restaurar**: comprueba el árbol con su `.sha256`, lo descifra si hace falta, une los segmentos del índice (descifrados; los de otro repositorio o dañados se ignoran con aviso) y reconstruye cada fichero fragmento a fragmento comprobando longitud, *frame* zstd y, con la clave de `key.age`, el HMAC; cada fichero se escribe con un nombre temporal junto al definitivo, se comprueba su SHA-256 y su tamaño y solo entonces se renombra; después, fecha y permisos de la fila (las carpetas conservan `rwx` para el dueño). Un patrón de `--include` (sintaxis *glob*; `*` también cruza `/`) selecciona además todo lo que hay dentro de una carpeta con ese nombre. No sobrescribe lo que ya existe sin `--overwrite`; los enlaces simbólicos (que Arka no guarda) se cuentan y se avisa. Rutas con `..`, absolutas, con unidad o barra invertida se rechazan. Si el índice no conoce un fragmento, lee una vez las tablas de todos los paquetes (el índice se reconstruye en memoria).
- **Repositorios cifrados**: abre `.arka/keys/identity.age` con la contraseña o `identity.recovery.age` con las 24 palabras (comprobadas contra la lista BIP-39 y su suma, la misma lista que la app), y con la identidad `key.age`, los segmentos, los árboles y los paquetes (por rangos: solo los bloques de 64 KiB de cada fragmento, como la app). La contraseña se pide por el terminal sin eco (3 intentos; si se escriben 12 palabras o más se toman como clave de recuperación), o llega por `--password-file`, `--recovery-key-file`, `--identity <fichero>` (identidad ya descifrada con `age -d`) o las variables `ARKA_RESTORE_PASSWORD` y `ARKA_RESTORE_RECOVERY_KEY`. Sin `key.age` legible se restaura igual (zstd y SHA-256), con un aviso de que no se comprueba el HMAC.
- **Versiones zip**: `list` las muestra; `restore` comprueba su `.sha256` y copia el zip (descifrado si es `.zip.age`) a la carpeta, para abrirlo con cualquier descompresor; `ls` explica que se abren con `unzip`.
- **`check`**: sin contraseña, el SHA-256 de cada paquete frente a su nombre y cada versión frente a su `.sha256`; con ella (o en un repositorio en claro), además, que cada fragmento de cada árbol está en el índice. `--read-data` lee y comprueba cada fragmento de cada paquete (descifrándolo entero en una carpeta temporal privada). `--rebuild-index` escribe un segmento consolidado (`kind = 1`, cifrado con `.arka/keys/recipients.txt` si el repositorio cifra) con las tablas de los paquetes válidos; nunca borra nada.
- **Códigos de salida**: 0 bien; 1 error (E/S, versión que no existe…); 2 uso incorrecto; 3 contraseña, clave de recuperación o identidad incorrecta; 4 repositorio dañado (un objeto o un fichero restaurado que no coincide con su SHA-256, fragmentos que faltan; también si algún fichero no se pudo restaurar).
- **Publicación** (`.github/workflows/release.yml`): cada trabajo compila `arka-restore` (en macOS los dos destinos y `lipo` a un binario universal, firmado con el certificado de la app si existe) y sube `arka-restore-macos-universal`, `arka-restore-windows-x86_64.exe` o `arka-restore-linux-x86_64` a la release; el trabajo de publicación les calcula su `.sha256` y los añade a `SHA256SUMS.txt`. Además se empaqueta dentro de la app como `externalBin` de Tauri (`app/binaries/arka-restore-<triple>`, solo en la CI con `--config app/tauri.tools.conf.json`, para que `pnpm tauri dev` no necesite el binario), que Tauri deja junto al ejecutable y firma con la app.
- **En los destinos**: la app busca su `arka-restore` junto al ejecutable (o en `ARKA_RESTORE_BIN`, `BackendConfig::restore_tool`) y, la primera vez que abre para escribir el repositorio de un destino de **volumen** en cada sesión, lo copia a `.arka/dedup/tools/arka-restore-<so>-<arq>[.exe]` (escritura atómica, `0755`) si falta o es otro (compara el SHA-256); en el mismo momento, en cualquier destino, reescribe `RECOVERY.md` si su texto es de una versión anterior. El nuevo `RECOVERY.md` (español e inglés) explica qué hay en la carpeta, dónde está o se descarga `arka-restore` y las cuatro órdenes. La hoja de recuperación imprimible (`RecoverySheet`) añade el apartado "Sin Arka, con arka-restore".
- **Pruebas**: `crates/restore-cli/tests/restore.rs` ejecuta el binario sobre los vectores congelados del formato (§10) dispuestos como repositorio (restaurar, selección, `check --read-data`, índice perdido y `--rebuild-index`, paquete alterado → código 4) y sobre repositorios generados de forma determinista en claro y cifrados (contraseña, palabras en mayúsculas, variable de entorno, contraseña errónea → código 3, versión zip copiada y descifrada); `app/tests/restore_cli_e2e.rs` restaura con `arka-restore` repositorios creados por la app (en claro, con dos versiones y una selección, y en *Este Mac* cifrado y bloqueado, con la contraseña y con las 24 palabras) comparando los SHA-256 con el origen, y comprueba `RECOVERY.md` y la copia de la herramienta.
- **Desviaciones**: no hay `export-zip` en la CLI (se restaura a una carpeta; "Exportar como zip" sigue en la app); en `.arka/dedup/tools/` solo se copia el `arka-restore` **del sistema** donde corre Arka (no los de los tres sistemas: la app solo lleva el suyo; los demás se descargan de la release), y la copia aún no se puede desactivar en el editor del destino; en *Este Mac* también se copia (es un volumen). El flujo de la release no se ha podido ejecutar fuera de GitHub (validado con `actionlint`).

## 17. Observabilidad

- `tracing` con *spans* por ejecución (`run_id`, `plan_id`, `server_id`), por fase y por conector.
- Logs: fichero rotativo de la app en `~/Library/Logs/Arka/arka.log` (macOS) o `%LOCALAPPDATA%\Arka\logs\arka.log` (Windows), un log por ejecución (§8.2) y la tabla `activity` para la UI. **Tamaño acotado**: `arka.log.<fecha>` rota cada día (UTC), se conservan los 14 últimos y cada día escribe como mucho 50 MB (`DailyCap`); el log de cada ejecución, como mucho 20 MB (`MAX_RUN_LOG_BYTES`). Al llegar al límite se escribe una línea que lo dice y el resto se descarta: un componente que registre en bucle nunca llena el disco. Los datos (`arka.db`, el estado del scheduler) van en `~/Library/Application Support/Arka` o `%APPDATA%\Arka`.
- Métricas para las gráficas: duración por fase, throughput, tamaño original y comprimido, ratio, tasa de éxito y crecimiento del repositorio.
- *Ajustes → Diagnóstico*: rutas, versión, estado de los proyectores y del scheduler, y "Exportar paquete de soporte" (sin secretos). La disponibilidad del llavero se comprueba con atributos (`SecretStore::exists`), nunca leyendo un secreto: abrir Diagnóstico no muestra el aviso de permisos de macOS.
- **Windows**: la app se compila como programa de ventana (`windows_subsystem = "windows"` en las versiones de distribución), así que no abre una consola detrás de la ventana; el log sigue en `%LOCALAPPDATA%\Arka\logs`. Todo proceso hijo (`pg_dump`, `mongodump`, `docker`, `git`, los scripts antes y después…) se lanza con `CREATE_NO_WINDOW` a través de `arka_engines::process`, para que tampoco abra la suya. `arka-restore` sigue siendo de consola (es una herramienta de línea de órdenes).

---

## 18. Estrategia de pruebas

| Nivel | Qué | Herramientas |
|---|---|---|
| Dominio | Invariantes, máquina de estados de `BackupRun`, **`RetentionEvaluator`** (propiedades §7.2 y §7.4) y `NextFireCalculator` | `cargo test`, `proptest`, `insta` |
| Aplicación | Handlers con *fakes* (repos, conectores, `Clock`, `StagingArea` y `DestinationStore` en memoria) | `tokio::test` |
| Contrato | La misma batería para cada implementación de `FileSource`, `DatabaseDumper` y `DestinationStore` | tests genéricos |
| Integración | MySQL 8 y MariaDB 11, Postgres 16, `atmoz/sftp` y servidor FTP | `testcontainers` (`--ignored`) |
| Ida y vuelta | BD: volcar → restaurar → `CHECKSUM TABLE` idéntico, con datos difíciles (binarios, emojis, `NULL`, fechas cero, JSON, decimales). Ficheros: zip → extraer → árbol y hashes idénticos | `testcontainers` + *fixtures* |
| Pipeline | Cancelación en cada fase, *panic* inyectado, disco lleno, red cortada, volumen desmontado, **fallo seguido de retención (no debe borrar nada)**, fallo de una copia (la ejecución sigue siendo correcta) | *fakes* con fallos programables |
| Repositorio | Escritura atómica (`.partial` huérfanos tras un *kill* -9) y `RebuildCatalog` | `tempfile` |
| Destinos | La misma batería de contrato para cada `DestinationStore` (volumen, SFTP, FTP, WebDAV y S3): nada visible con el nombre definitivo hasta `commit`, huérfanos limpiados, `scan` coherente. Volumen desmontado a mitad de escritura, FAT32 con más de 4 GB, sincronizador al volver un destino | `tempfile`, `testcontainers` (`atmoz/sftp`, FTP, WebDAV y MinIO), *fakes* HTTP para Drive, Dropbox y OneDrive |
| Cifrado | Ida y vuelta (cifrar → descifrar con Arka y con la CLI `age` → mismos hashes), cambio de contraseña sin tocar versiones, contraseña errónea rechazada y ningún secreto en `arka.db` ni en los logs | `age`, `insta` |
| Deduplicación · troceado | Determinismo (mismos cortes con cualquier tamaño de lectura y en dos pasadas), localidad (insertar o borrar *k* bytes solo cambia los fragmentos vecinos), límites `MIN`/`MAX`, y los **vectores de prueba** del formato byte a byte | `proptest`, *fixtures* |
| Deduplicación · formato | Ida y vuelta de paquetes, segmentos y árboles; tablas y cabeceras corruptas o truncadas rechazadas sin *panic* (*fuzz* del lector); `arka-restore` reproduce los vectores y restaura repositorios de la app, en claro y cifrados | `cargo fuzz`, `insta` |
| Deduplicación · objetos | La batería de contrato de `RepositoryObjects` en volumen, SFTP, FTP, S3 y WebDAV: nada visible antes de confirmar, listas por prefijo coherentes, lecturas por rango exactas, restos limpiados; **inyección de cortes** a mitad de cada objeto | `tempfile`, `testcontainers` (`atmoz/sftp`, FTP, MinIO, `rclone serve webdav`) |
| Deduplicación · pipeline | Primera copia, segunda sin cambios (0 bytes leídos por SFTP), un cambio en medio de un fichero grande (≈ 1–2 fragmentos nuevos), fallos inyectados en cada paso de `Storing` (nunca un árbol sin sus fragmentos), cancelación en cada fase, adopción tras un cierre, copia atrasada que queda pendiente y se completa, restaurar todo y una selección con hashes iguales | *fakes* con fallos programables, e2e `--ignored` |
| Deduplicación · compactación | **Seguridad** (`proptest` con secuencias de ejecuciones, borrados, compactaciones y cortes): todo fragmento nombrado por un árbol presente se puede leer; idempotencia; nunca concurre con un escritor; cede el sitio; la cuota con fragmentos compartidos (§6.11.3) | `proptest`, *fakes* |
| Ancho de banda | Cubo de fichas con reloj simulado, franjas (bordes, medianoche, cambio de hora), varios ámbitos a la vez; e2e con MinIO limitado | `tokio::time::pause`, `testcontainers` |
| Contenedores | `GroupMembershipResolver` (propiedades: cada contenedor en un solo grupo, prioridad por orden, regla exacta antes que patrón, un contenedor recreado conserva su grupo) y `MoveContainerToGroup` entre agregados. `ContainerInventory`: transiciones, bucle de reinicios y observaciones idénticas sin eventos. Monitor: con `Off` o en pausa **no se conecta**, `OnDemand` cierra a los 30 s y `Always` cambia de cadencia. Contrato de `ContainerProbe` (API y CLI) e integración con `docker:dind` + `sshd`; endpoints fuera de la lista blanca rechazados. Fase 3: las dos listas blancas no se solapan; acciones con confirmación, auditoría, espera de la plaza y monitorización activa (*fakes*); histórico (agregación por minuto, fusión en horas y purga con reloj fijo; muestras en paralelo con acciones en el runtime multihilo); integración con `docker:dind` + `sshd`: reiniciar/parar/arrancar, logs (cola y `follow` cancelado) e ida y vuelta de una BD MySQL y PostgreSQL en contenedor | `proptest`, *fakes* con `Clock`, `testcontainers` |
| Frontend | Componentes y hooks con IPC simulado; lógica de estados de las líneas | `vitest`, `@testing-library/react` |
| E2E / visual | Esquema con cada estado de línea y la expansión de nodos (*snapshots* en *frames* clave); flujo del asistente. Contra el *bundle* de producción (`vite build` + `vite preview`, el que carga la ventana de Tauri), no contra el servidor de desarrollo: allí cada contexto nuevo pedía ~650 módulos sin empaquetar y React en modo desarrollo, y el primer pintado del esquema rozaba los 5 s de `expect` en la CI. `E2E_SERVER=dev` usa el servidor de desarrollo | `playwright` |

---

## 19. Roadmap por fases

| Fase | Objetivo | Entregables |
|---|---|---|
| **0 · Cimientos** | Repositorio listo | Workspace Cargo + Tauri 2 + Vite, tauri-specta, CI (fmt, clippy, test, lint), tokens, presets de motion, **esquema con datos simulados** y todos los estados de línea y la expansión animados |
| **1 · MVP** | Copias reales y automáticas a este Mac | Servidores (MySQL, SFTP, Local), tareas de BD y ficheros, pipeline completo con verificación, **scheduler**, retención "últimas N" + `min_keep`, proteger versiones, **registro de copias y de actividad**, esquema en vivo, **grupos de servidores**, **restaurar BD, ficheros o ambos a un momento, con copia previa**, barra de menús, login item y anti-reposo |
| **2 · Robustez** | Funciona sola durante meses | Retención completa (días, GFS, espacio máximo) con previsualización, reintentos, FTP/FTPS, PostgreSQL, túnel SSH, notificaciones, verificación periódica, `RebuildCatalog`, **destinos** (disco externo, pendrive, NAS, SFTP y FTP/FTPS, con copias pendientes y sincronizador), **cifrado con contraseña por destino** y **monitorización de contenedores** (acceso Docker, modos `Off`/`OnDemand`/`Always`, pestaña Contenedores, insignia en el esquema y actividad) |
| **3 · Recuperación** | Cerrar el ciclo | Prueba de restauración, orígenes MongoDB, Redis y volúmenes Docker, Restaurar desde destinos remotos y cifrados, destinos **S3-compatibles** (Amazon S3, Cloudflare R2, Backblaze B2, MinIO) y **WebDAV**, SQLite, gráficas y *sunburst* de espacio, **acciones sobre contenedores** con confirmación, histórico reducido de métricas y copias desde contenedores de BD |
| **4 · Más allá** | Escala y offsite | Scripts antes y después, condiciones de ejecución, informe semanal y email, calendario de copias, importar `~/.ssh/config`, VSS en Windows, versiones para Windows y Linux; y, planificados en ADR-013: **copias incrementales deduplicadas** de ficheros (RF-66), **límite de ancho de banda** (RF-67, independiente del resto) y **`arka-restore`** (RF-68) |

---

## 20. Riesgos y preguntas abiertas

### Riesgos

| Riesgo | Mitigación |
|---|---|
| Casos límite del volcado nativo de MySQL (`DEFINER`, tipos espaciales, charsets) | Pruebas de ida y vuelta y `MysqldumpCliDumper` como alternativa |
| Destino principal lleno o desconectado | Comprobación previa de espacio, aviso en el nodo del destino, retención por espacio y estado `DestinationUnavailable` |
| El Mac duerme o la app está cerrada | Barra de menús, login item, *power assertion* durante las copias y recuperación de misfires |
| Ficheros que cambian durante la copia | Avisos por fichero y versión "con avisos"; en el futuro, *snapshots* del lado del servidor |
| Rendimiento del esquema con muchas líneas animadas | Capa de partículas en canvas, pausa cuando no es visible, presupuesto medido en CI |
| Todas las copias en una sola máquina (sin offsite) | Destinos de copia (pendrive, NAS, SFTP o nube, ADR-011) y aviso en el asistente de tareas si ninguna copia queda fuera de este Mac |
| El acceso al socket de Docker equivale a `root` | Solo lectura con lista blanca de endpoints, aviso en el asistente, `Off` sin conexión y pausa global |
| El servidor prohíbe el reenvío de sockets o usa Docker *rootless* / Podman | Alternativa por `exec` + CLI y ruta del socket configurable; el error se explica en el nodo |
| Muchos contenedores saturan la conexión o la UI | `stats` solo con alguien mirando, 8 canales como máximo, plegado y zoom semántico, y *sparklines* en canvas |
| Un fallo en la compactación o en una escritura deja una versión incremental sin sus fragmentos | Árbol como punto de confirmación tras paquetes y segmento, orden seguro de la compactación, candados, comprobación de presencia, caché con confirmación por segmento, `proptest` con cortes inyectados y verificación rotatoria con autorreparación (ADR-013) |
| Una versión incremental no se puede abrir sin Arka | Formato abierto con vectores de prueba, `arka-restore` en cada release y en los volúmenes, `RECOVERY.md` en cada repositorio y "Exportar como zip" (§16.4) |
| Detección de cambios engañada (fecha y tamaño iguales con otro contenido) | `inode`/`ctime` en local, margen de 2 s, lectura completa periódica (30 días) y lectura siempre en FTP sin `MLSD` |
| Contraseña de cifrado perdida | Clave de recuperación de 24 palabras (§16.1.10), aviso explícito, contraseña pedida dos veces, fortaleza mínima y hoja de recuperación imprimible. Sin contraseña ni clave de recuperación, Arka no puede recuperar las copias |
| Reinstalar o cambiar de equipo | Todo lo necesario viaja con las copias en `.arka/` (configuración, claves cifradas y manifiestos): asistente "Recuperar Arka" con una sola contraseña (§16.2) |
| Pendrive o disco desenchufado a mitad de escritura | Escritura atómica, limpieza de huérfanos al montar y botón Expulsar que espera a las escrituras |
| Las APIs de Drive, Dropbox u OneDrive cambian o limitan peticiones | `opendal`, reintentos con *backoff*, alcance mínimo y fase 4; si un servicio no es fiable, cliente propio sobre `reqwest` |

### Preguntas abiertas

1. ¿Cuál será el destino principal habitual: disco interno del Mac mini, disco externo o NAS? Afecta a la ubicación del staging.
2. Los servidores con BD, ¿exponen el puerto MySQL o hay que entrar siempre por túnel SSH? Si es lo segundo, el túnel pasaría a la fase 1.
3. En las copias de ficheros, ¿siempre son completas (cada versión es un zip completo) o hace falta pronto un modo incremental para carpetas muy grandes?
4. ¿Hace falta acceso desde otro equipo (ver el esquema del Mac mini desde un portátil)? Implicaría una UI web servida por el Mac (fase 4+).
5. ¿Nombre definitivo e identidad visual (logo, color de acento)?
6. Contenedores: ¿hace falta soportar Podman y Docker *rootless* desde el principio, o basta con el socket estándar?
7. Contenedores: ¿los umbrales de "degradado" (CPU > 90 % durante 1 min, memoria > 90 %) deben ser configurables por servidor?
8. Destinos cifrados: ¿hay que ocultar también los nombres de servidores y tareas en las carpetas del destino (nombres opacos)?
9. ¿Se permite un destino remoto (S3, Drive…) como **principal**? El diseño lo admite, pero las copias pendientes se entregarían descargando desde él.
10. Copias incrementales (ADR-013): ¿debe el asistente **elegir** el modo incremental por defecto para orígenes grandes, en vez de solo recomendarlo? (Recomendación: solo recomendarlo hasta tener datos de uso.)
11. ¿Merece la pena deduplicar los **volcados de BD** ? Depende del tamaño y la tasa de cambio de los volcados reales; se medirá antes de decidir.
