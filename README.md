<div align="center">

<img src="app/icons/128x128@2x.png" width="96" alt="Arka" />

# Arka

**Copias de seguridad de bases de datos y ficheros de tus servidores, guardadas en tu Mac.**
Un *Acronis True Image* para servidores: MySQL/MariaDB, SFTP y carpetas locales, con tareas programadas, versiones, retención y un esquema vivo de todo lo que está pasando.

`Rust` · `Tauri 2` · `React 19` · `DDD + CQRS + Hexagonal` · `macOS`

</div>

![Esquema principal con una copia en curso](docs/ui/screenshots/01-schematic-dark-copying.png)

> **Estado:** MVP en desarrollo. El backend en Rust está completo y probado, y la interfaz está terminada sobre un backend simulado. Ahora se está montando la app Tauri que conecta las dos partes. Ver el [plan del MVP](docs/PLAN-MVP.md).

---

## Qué hace

- **Esquema vivo de servidores**: cada servidor se conecta con una línea a *Este Mac*. Si tiene base de datos y ficheros, se abre en ramas, una por recurso. El color y el movimiento de cada línea indican su estado:

  | Línea | Significa |
  |---|---|
  | 🟢 verde con partículas que viajan hacia el Mac | **copiando ahora** (la velocidad de las partículas sigue a los MB/s reales) |
  | 🟢 verde tenue con un destello periódico | activa y al día |
  | 🟢 verde discontinua | pendiente (nunca copiada o a punto de ejecutarse) |
  | 🟠 ámbar | aviso: reintentando, cuota de espacio superada o copia antigua |
  | 🔴 roja y cortada con ✕ | la última copia falló |
  | ⚫ gris | servidor sin conexión o tarea desactivada |

- **Copias de bases de datos**: volcado nativo de MySQL/MariaDB a `.sql` con una transacción consistente, sin necesitar `mysqldump`. Se pueden elegir tablas y guardar solo la estructura de algunas.
- **Copias de ficheros** por SFTP o desde una carpeta local, con filtros *glob*. Se comprimen en streaming, sin copia temporal.
- **Cada copia es una versión** `.zip`, con `manifest.json` y checksum SHA-256, que se verifica antes de registrarse. Se escribe como `.partial` y se renombra de forma atómica, así que nunca queda una versión a medias.
- **Retención**: últimas *N*, últimos *D* días, GFS (diarias, semanales, mensuales y anuales), espacio máximo y mínimo garantizado, además de versiones protegidas. **Una copia fallida nunca borra versiones antiguas.**
- **Tareas programadas**: cron, intervalo o un selector visual. Cada copia corre aislada en su propia tarea, con límites de concurrencia global y por servidor. Las copias perdidas mientras el Mac estaba apagado se recuperan.
- **Registro completo**: todas las versiones (también las borradas, con su motivo) y toda la actividad, con un mapa de calor de 12 semanas y el detalle de fases de cada ejecución.
- **Pensada para un Mac mini siempre encendido**: icono en la barra de menús, inicio con la sesión, impide el reposo mientras copia y guarda las contraseñas en el llavero de macOS.

---

## Capturas

### Esquema

| Panel de un recurso | Este Mac |
|---|---|
| ![Panel lateral](docs/ui/screenshots/04-schematic-side-panel.png) | ![Panel del Mac](docs/ui/screenshots/05-schematic-mac-panel.png) |
| **Tema claro** | **Servidor plegado** |
| ![Tema claro](docs/ui/screenshots/02-schematic-light-copying.png) | ![Servidor plegado](docs/ui/screenshots/03-schematic-server-collapsed.png) |
| **30 servidores (zoom semántico)** | **Paleta de comandos ⌘K** |
| ![Modo estrés](docs/ui/screenshots/06-schematic-stress.png) | ![Paleta de comandos](docs/ui/screenshots/09-command-palette.png) |

### Tareas y asistente

| Lista de tareas | Recurso: tablas de la BD |
|---|---|
| ![Tareas](docs/ui/screenshots/2x-tasks-list.png) | ![Recurso BD](docs/ui/screenshots/2x-wizard-2-resource-db.png) |
| **Programación** | **Retención: simulación de 90 días** |
| ![Programación](docs/ui/screenshots/2x-wizard-3-schedule.png) | ![Retención](docs/ui/screenshots/2x-wizard-4-retention.png) |
| **Opciones de compresión** | **Resumen** |
| ![Opciones](docs/ui/screenshots/2x-wizard-5-options.png) | ![Resumen](docs/ui/screenshots/2x-wizard-6-summary.png) |

### Registro

| Copias | Actividad |
|---|---|
| ![Registro de copias](docs/ui/screenshots/2x-catalog-versions.png) | ![Actividad](docs/ui/screenshots/2x-catalog-activity.png) |
| **Detalle de una ejecución** | **Ejecución fallida** |
| ![Detalle de ejecución](docs/ui/screenshots/2x-catalog-run-detail.png) | ![Ejecución fallida](docs/ui/screenshots/2x-catalog-run-failed.png) |

### Servidores y ajustes

| Servidores | Prueba de acceso y huella SSH |
|---|---|
| ![Servidores](docs/ui/screenshots/2x-servers.png) | ![TOFU](docs/ui/screenshots/2x-servers-tofu.png) |
| **Ajustes** | **Diagnóstico** |
| ![Ajustes](docs/ui/screenshots/2x-settings.png) | ![Diagnóstico](docs/ui/screenshots/2x-settings-diagnostics.png) |

---

## Arquitectura

Backend 100 % Rust, con **DDD + CQRS + arquitectura hexagonal**. La regla de dependencias la impone el compilador: cada capa es un crate.

```mermaid
flowchart LR
    UI["ui/<br/>React · Motion · React Flow"] -- IPC tipado --> APP["app/<br/>Tauri 2 · composition root"]
    APP --> INFRA["crates/infrastructure<br/>SQLite · conectores · scheduler · executor"]
    APP --> APPL["crates/application<br/>CQRS · puertos · pipeline"]
    INFRA --> APPL
    INFRA --> ENG["crates/engines<br/>volcado MySQL · zip · SFTP"]
    APPL --> DOM["crates/domain<br/>agregados · retención · reglas"]
```

| Crate / carpeta | Responsabilidad |
|---|---|
| `crates/domain` | Agregados `Server`, `BackupPlan`, `BackupRun` y `BackupVersion`; retención, programación y nombres. Sin I/O. |
| `crates/application` | Buses de comandos y consultas, puertos (traits), el **pipeline de copia** y la regla de estado de cada línea del esquema. |
| `crates/engines` | Motores de bajo nivel: volcado nativo de MySQL, zip en streaming con verificación, SFTP y ficheros locales. |
| `crates/infrastructure` | SQLite con outbox y proyecciones, adaptadores de los conectores, repositorio local de versiones, llavero, scheduler, executor y monitor de salud. |
| `app` | Binario Tauri: wiring, comandos IPC, puente de eventos, barra de menús y arranque con la sesión. |
| `ui` | Interfaz: esquema, tareas, registro, servidores y ajustes. |

Pipeline de cada copia:

```
Preparar → Extraer (volcado SQL / ficheros) → Comprimir → Verificar (CRC + SHA-256) → Registrar → Retención → Limpiar
```

El diseño completo está en el **[SDD](docs/SDD.md)**, y las reglas para quien contribuya (personas o agentes de IA), en **[AGENTS.md](AGENTS.md)**.

---

## Puesta en marcha

### Requisitos

- macOS 13+ (Apple Silicon o Intel)
- [Rust](https://rustup.rs) (stable; `rust-toolchain.toml` fija los componentes)
- Node 22+ y [pnpm](https://pnpm.io)
- Docker (solo para los tests de integración)

Si instalaste `rustup` con Homebrew, añade los binarios al PATH:

```bash
echo 'export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"' >> ~/.zshrc
```

### Solo la interfaz (con backend simulado)

```bash
cd ui && pnpm install && pnpm dev
```

Abre http://localhost:5173. Algunos parámetros útiles: `?stress=1` (30 servidores), `?empty=1` (primer uso) y `?seed=N`.

### La app completa

> Se está terminando de conectar en la oleada 4 del MVP.

```bash
pnpm --dir ui install
```

```bash
cd app && pnpm dlx @tauri-apps/cli@2 dev
```

Los datos de la app se guardan en `~/Library/Application Support/Arka/` y las copias, por defecto, en `~/ArkaBackups/`. La ubicación se cambia en Ajustes.

---

## Tests

```bash
cargo test --workspace --all-features
```

```bash
cargo test --workspace --all-features -- --include-ignored --skip keychain_store_follows_the_contract
```

```bash
cd ui && pnpm lint && pnpm typecheck && pnpm test && pnpm test:e2e
```

El segundo comando incluye los tests de integración con Docker: ida y vuelta del volcado en **MySQL 8.4 y MariaDB 11** (los checksums coinciden tabla a tabla tras restaurar), SFTP con verificación de la huella y el pipeline completo con retención real en disco.

---

## Roadmap

| Fase | Contenido |
|---|---|
| **1 · MVP** *(en curso)* | MySQL, SFTP y local; pipeline completo; scheduler; retención; registro; esquema en vivo; barra de menús |
| **2 · Robustez** | FTP/FTPS, PostgreSQL, túnel SSH, notificaciones, verificación periódica y reconstrucción del registro |
| **3 · Recuperación** | Restaurar BD y ficheros, cifrado AES-256, SQLite y exportar la configuración |
| **4 · Más allá** | Réplica remota (SFTP/S3), ficheros incrementales, límite de ancho de banda y Windows/Linux |

## Documentación

- [SDD: diseño completo](docs/SDD.md)
- [Plan de implementación del MVP](docs/PLAN-MVP.md)
- [AGENTS.md: convenciones y reglas de arquitectura](AGENTS.md)
