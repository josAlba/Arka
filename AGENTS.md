# AGENTS.md — Arka Backup

Guía operativa para **agentes de IA y personas** que trabajen en este repositorio. Es de lectura obligatoria antes de cambiar nada.

> **Fuente de verdad del diseño:** [`docs/SDD.md`](docs/SDD.md).
> Si un cambio contradice el SDD, primero se actualiza el SDD (o se crea un ADR en `docs/adr/`) y después se programa. Nunca al revés.
>
> **Interfaz:** antes de crear, cambiar o revisar cualquier cosa en `ui/`, lee la skill del tema, [`.claude/skills/arka-theme/SKILL.md`](.claude/skills/arka-theme/SKILL.md) (§5.2). Vale para cualquier agente, tenga o no soporte de skills.

---

### Mantenimiento del tema

Antes de editar o revisar el frontend, abre [arka-theme](.claude/skills/arka-theme/SKILL.md). La guía es única. Consulta después los componentes reales que vayas a utilizar.

Al cambiar cualquier elemento gráfico decide si cambia la regla de uso. **Actualiza la skill en el mismo cambio** si introduces o modificas una primitiva, variante, token, patrón reutilizable, estado, interacción, animación o criterio de accesibilidad. Ajusta primero el SDD si cambia el contrato. **No la edites** por aplicar una regla existente, corregir una instancia aislada, cambiar datos o traducir textos sin alterar el patrón. En la revisión indica la decisión y el motivo.

## 1. Qué es esto

Aplicación de escritorio en **Rust + Tauri 2** (frontend **React 19 + TypeScript + Motion + React Flow**) para hacer copias de seguridad de bases de datos (MySQL/MariaDB, PostgreSQL, SQLite) y ficheros (local, SFTP, FTP/FTPS), con tareas programadas que corren en paralelo y aisladas. Trae los datos de los servidores a **este Mac**: vuelca la BD a `.sql` o empaqueta ficheros, lo comprime en `.zip`, lo verifica y lo guarda como **versión** en uno o varios **destinos** (este Mac, discos externos, pendrives, NAS, SFTP/FTP o la nube), cifrada con contraseña si el destino lo pide, aplicando la **retención** (cuántas versiones se mantienen en cada destino) y dejando constancia en el **registro** (ver ADR-011). La pantalla principal es un **esquema animado** de servidores → recursos → este Mac → destinos. Además, la pestaña **Contenedores** muestra, en un esquema propio, el estado y el consumo de los contenedores Docker de cada servidor (solo lectura, por SSH y activable por servidor; ver ADR-010).

Arquitectura: **DDD + CQRS + Hexagonal (puertos y adaptadores) + SOLID**.

---

## 2. Mapa del repositorio

```
crates/domain/          Entidades, agregados, VOs, eventos y servicios de dominio. SIN I/O.
crates/application/     Commands, Queries, Handlers, Buses, Puertos (traits) y Proyectores.
crates/infrastructure/  Adaptadores: SQLite, conectores, destinos, cifrado, zip, scheduler, executor, keychain y outbox.
app/                    Binario Tauri: composition root (wiring.rs), comandos IPC, eventos y bandeja.
crates/engines/         Protocolos de bajo nivel (SSH, SFTP, FTP, clientes de BD, zip, S3, WebDAV…). Sin dominio.
crates/dedup/           Formato de los repositorios deduplicados (ADR-013): troceado, paquetes, índice, árbol y caché. Síncrono, sin red ni dominio.
crates/restore-cli/     `arka-restore`: CLI para recuperar las copias sin Arka (ADR-013 punto 8). Solo depende de `dedup` (y `arka-time`); sin dominio ni Tauri.
crates/platform/        FFI con el sistema (energía, red, despertar, VSS): el único crate con `unsafe` (ADR-012).
crates/time/            `arka-time`: tipos de fecha y hora sobre `jiff` y los formatos RFC 3339 que se guardan. Puro, sin I/O.
ui/                     Frontend React. ui/src/bindings.ts está GENERADO: no se edita a mano.
docs/                   SDD.md, adr/ y ui/ (tokens y catálogo de animaciones).
.claude/skills/         Skills del proyecto: `arka-theme` (tema visual y animación de la interfaz).
```

---

## 3. Comandos habituales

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

# App completa
pnpm tauri dev                               # desarrollo con recarga en caliente
pnpm tauri build                             # binario de distribución

# Regenerar tipos IPC (tras cambiar un comando o DTO en Rust)
cargo run -p arka-app --example export-bindings
```

**Antes de dar una tarea por terminada**, ejecuta `fmt`, `clippy`, `test` y, si tocaste `ui/`, `lint`, `typecheck` y `test`. No se reporta "hecho" con avisos ni pruebas en rojo.

---

## 4. Reglas de arquitectura (no negociables)

### 4.1 Regla de dependencias

```
app ──► infrastructure ──► application ──► domain
            ├──► engines (protocolos)
            ├──► dedup (formato deduplicado, ADR-013)
            └──► platform (FFI)
  └──────────────────────► application
```

- `domain` **no** depende de `tokio`, `sqlx`, `serde`, `tauri` ni de ningún crate de I/O. Solo se permiten: `thiserror`, `arka-time` (tipos de `jiff`), `uuid`, y utilidades puras (`nonempty`, `globset` si hace falta para VOs).
- `application` depende solo de `domain` (más `async-trait`, `futures`, `tokio-util` para `CancellationToken` y `tracing`). Define los **puertos** como traits y nunca importa infraestructura.
- `infrastructure` implementa puertos. No contiene reglas de negocio.
- `engines` y `dedup` son bibliotecas de bajo nivel que en producción solo usa `infrastructure` (y, en el caso de `dedup`, la CLI `arka-restore`): **no** dependen de `domain` ni de `application`. `dedup` además es síncrono y no usa la red (`tokio`, `hyper`, `russh` y `sqlx` le están prohibidos); quien lo llama lo hace desde `spawn_blocking`.
- `app` es el **único** lugar donde se instancian implementaciones concretas y se conectan (`wiring.rs`).
- **La comprobación es automática**: `app/tests/architecture.rs` (incluido en `cargo test --workspace` y en la CI) falla si se rompe la regla de dependencias, si el dominio hace I/O, usa async, el reloj o serde, si la aplicación salta sus puertos (`Utc::now()`, `std::fs`, procesos o SQL) o si una consulta escribe (CQRS). Si necesitas algo que el test prohíbe, la respuesta es un puerto nuevo, no una excepción en el test.

### 4.2 DDD

- Los agregados (`Server`, `BackupPlan` y `BackupRun`) protegen sus invariantes: **campos privados**, constructores que validan y métodos con nombre de negocio (`run.start()`, `plan.disable()`), nunca *setters*.
- Los agregados se referencian **solo por ID** (`ServerId`, `PlanId`).
- Los VOs se validan en `TryFrom`/`new`; un VO inválido no puede construirse.
- Cada mutación de un agregado registra **eventos de dominio** (`pull_events()`), y el handler los guarda en el *outbox* en la misma transacción.
- Usa el **lenguaje ubicuo** del glosario del SDD (§1.3). Si aparece un concepto nuevo, añádelo allí.

### 4.3 CQRS

- **Comando**: muta y devuelve `()` o un ID. **Consulta**: no muta nunca y lee de las tablas `rm_*` (read models) o de conectores en vivo (solo `BrowseSource`).
- Un handler por fichero: `application/src/commands/run_plan_now.rs` contiene `RunPlanNow` y `RunPlanNowHandler`.
- La UI **no calcula estado de dominio**: lo pide con consultas y reacciona a `readmodel://invalidated`.
- El progreso en vivo (`run://progress`) es telemetría efímera: **no** es un evento de dominio y no se persiste.

### 4.4 SOLID aplicado

| Principio | Cómo se aplica aquí |
|---|---|
| **S** | Un handler = un caso de uso. Un conector = un protocolo. Componentes de UI pequeños, con la lógica en hooks. |
| **O** | Los conectores nuevos se añaden implementando traits y registrándolos en `ConnectorRegistry`; no se añaden ramas `match` en dominio ni en aplicación. |
| **L** | Toda implementación de un puerto (`FileSource`, `DatabaseDumper`, `DestinationStore`) pasa la **misma batería de pruebas de contrato** (`infrastructure/tests/contract/`). |
| **I** | Puertos pequeños: `DatabaseDumper`, `FileSource`, `StagingArea`, `DestinationStore`, `Encryptor`, `VolumeWatcher`, `Archiver`, `HealthProbe`, `ContainerProbe`, `SecretStore`, `Clock`, `SystemInfo` y `PowerGuard`. Nada de un `Connector` gigante. |
| **D** | Los handlers reciben `Arc<dyn Puerto>`. El tiempo se obtiene de `Clock` y nunca de `Utc::now()` directamente fuera de infraestructura. |

---

## 5. Convenciones de código

### 5.1 Rust

- Edición 2024 y MSRV fijada en `rust-toolchain.toml`.
- **Errores**: `thiserror` en `domain`, `application` e `infrastructure`, con enums por capa (`DomainError`, `AppError`, `ConnectorError`). `anyhow` solo en `app/` y en tests.
- **Prohibido** `unwrap()`, `expect()` y `panic!` fuera de tests y de `main` (en ese caso, con un mensaje explicativo). Usa `?`.
- Nada de bloquear el runtime: el trabajo CPU (zip, hash, cifrado) va en `tokio::task::spawn_blocking`. No uses `std::thread::sleep` ni `std::fs` en código async (usa `tokio::fs`).
- Todo trabajo largo acepta un `CancellationToken` y lo comprueba en puntos seguros.
- Secretos: `secrecy::SecretString`; nunca se registran en logs ni se derivan con `Debug` en claro.
- IDs: UUID v7 en *newtypes* (`pub struct PlanId(Uuid)`).
- Logging: `tracing` con campos estructurados (`info!(run_id=%id, phase=?p, "phase started")`), sin `println!`.
- Módulos: un concepto por fichero, `mod.rs` mínimo y `pub(crate)` por defecto.
- Los identificadores, comentarios de código y mensajes de commit van **en inglés**. La documentación (`docs/`) y los textos de la UI van **en español** mediante i18n.

### 5.2 Frontend

- TypeScript `strict`. Prohibidos `any` y `as` sin justificación en un comentario.
- Estructura por *feature*: `ui/src/features/<feature>/{components,hooks,routes}`. Las *features* son `schematic` (pantalla principal), `containers` (pestaña Contenedores), `destinations` (pantalla Destinos), `tasks`, `catalog` (registro), `servers`, `restore` y `settings`.
- **Datos del backend**: solo a través de `ui/src/lib/ipc.ts`, con consultas en react-query (`useXxxQuery`) y comandos como mutaciones (`useXxxMutation`). No se invoca `invoke()` directamente desde componentes.
- **Estado efímero** (progreso en vivo, selección o paneles) en zustand; el estado de servidor en react-query; nunca se duplica.
- Todo texto visible pasa por i18n (`t('plans.create.title')`), sin literales en JSX.
- **Arka es multiplataforma**: ningún texto da por hecho macOS. Se escriben en la forma de macOS («este Mac», «llavero», `⌘K`) y `ui/src/lib/platform.ts` los adapta a Windows y Linux; los literales pasan por `platformWording()` y los textos de Rust usan `format::THIS_COMPUTER` y `format::SECRET_STORE` (skill `arka-theme`, «Textos en cada sistema»).
- **Tema**: la skill [`arka-theme`](.claude/skills/arka-theme/SKILL.md) es de lectura obligatoria antes de tocar la interfaz: qué token, tamaño, radio, superficie, primitiva y preset se usa en cada caso. `design-system/theme.test.ts` hace fallar `pnpm test` si una vista se sale de ella.
- Estilos: Tailwind v4 con **tokens CSS** de `design-system/tokens.css`. No se escriben colores hex, tamaños de letra ni duraciones en componentes; se usan los alias (`bg-ok`, `text-ok`, `text-sm`, `duration-smooth`) o, en `style`, `var(--line-active)` y similares.

### 5.3 Animación (parte central del producto)

- **Solo se usan presets** de `ui/src/design-system/motion.ts` (`instant`, `quick`, `smooth`, `spring.snappy`, `spring.soft`, `draw`, `flow`, `celebrate`, `alarm` y `ambient`). Si necesitas uno nuevo, añádelo allí y documéntalo en el SDD §14.6.
- Los **estados de línea del esquema** (copiando, al día, pendiente, aviso, error, sin conexión, desactivada) están definidos en el SDD §14.3; no se inventan estados nuevos sin actualizar esa tabla.
- Las partículas de flujo se dibujan en una **única capa canvas**, nunca como nodos DOM.
- Solo se animan `transform`, `opacity` y, como excepción, `filter`. Nunca `width`, `height`, `top`, `left` ni `box-shadow` en bucle.
- **Toda animación comunica algo** (estado, progreso, causa o efecto). Si no responde a una pregunta del usuario, sobra.
- `prefers-reduced-motion` y el ajuste "Movimiento reducido" se respetan siempre mediante el hook `useMotionPreference()`. Con movimiento reducido no hay bucles, ni partículas, ni *shake*; solo *fades* cortos.
- El estado nunca se transmite **solo** con color ni **solo** con movimiento: siempre lleva icono y texto (o `aria-label`).
- Los bucles son clases de `design-system/loops.css` (nunca `animate-spin` ni `repeat: Infinity`) y se pausan cuando el componente no es visible (`IntersectionObserver` o `visibilitychange`).
- El progreso se interpola con `useSpring` entre muestras; no se pinta el valor crudo.
- Presupuesto: 60 fps con 50 nodos y 5 ejecuciones. Si añades algo al mapa de topología, mídelo.

---

## 6. Recetas

### 6.1 Añadir un comando CQRS

1. Si cambia el dominio: método en el agregado, su invariante, su evento y las pruebas en `domain`.
2. `application/src/commands/<nombre>.rs`: `struct <Nombre>` + `impl Command` + `<Nombre>Handler` + pruebas con *fakes*.
3. Registrar el handler en el `CommandBus` dentro de `app/src/wiring.rs`.
4. `app/src/ipc/<contexto>.rs`: `#[tauri::command] #[specta::specta]` que solo despacha.
5. Regenerar `bindings.ts`, crear el hook `useXxxMutation` en `ui/src/lib/ipc.ts` y conectarlo en la UI.
6. Si afecta a un read model, actualizar el proyector y emitir la invalidación de las *query keys*.

### 6.2 Añadir una consulta

1. Diseñar primero el **read model** según lo que necesita la pantalla (desnormalizado, sin joins en caliente).
2. Migración `rm_*`, un proyector idempotente y una prueba de reconstrucción.
3. `application/src/queries/<nombre>.rs` con su handler, registro e IPC; después `bindings` y `useXxxQuery`.

### 6.3 Añadir un conector (p. ej. FTP)

1. `infrastructure/src/connectors/ftp/`: implementar los puertos que apliquen (`FileSource` y `HealthProbe`).
2. Añadir la variante en `Access` (dominio) **solo** con su configuración validada, sin lógica de protocolo.
3. Registrarlo en `ConnectorRegistry`.
4. Pasar la **batería de contrato** del puerto, más una prueba de integración con `testcontainers`.
5. En la UI: icono, formulario en el asistente de servidores y entrada en la matriz del SDD §11.2.

### 6.3 bis Añadir un tipo de destino (p. ej. WebDAV)

1. `infrastructure/src/destinations/<tipo>/`: implementar `DestinationStore` con su escritura atómica (nada visible con el nombre definitivo hasta `commit`).
2. Añadir la variante en `DestinationKind`/`DestinationLocation` (dominio) **solo** con su configuración validada; los secretos, como `SecretRef`.
3. Registrarlo en `DestinationRegistry`.
4. Pasar la **batería de contrato** de `DestinationStore` más una prueba de integración con `testcontainers` (o un *fake* HTTP si no hay imagen).
5. En la UI: icono, paso del asistente de destinos y entrada en la matriz del SDD §11.4. El cifrado no se toca: lo aplica `Encryptor` para cualquier destino.

### 6.4 Añadir una animación o un estado visual

1. Comprobar si cubre una pregunta del usuario (§5.3). Si no, no se añade.
2. Usar o crear un preset en `motion.ts` (o un bucle en `loops.css`), según la skill `arka-theme`.
3. Implementar también la variante de movimiento reducido.
4. Hacer un snapshot visual en Playwright del *frame* final y comprobar que no baja de 60 fps en el panel.
5. Documentarla en el catálogo del SDD §14.6.

---

## 7. Pruebas y definición de "hecho"

Una tarea está **hecha** cuando:

- [ ] Compila sin avisos: `cargo clippy -D warnings`, `pnpm lint` y `pnpm typecheck`.
- [ ] Tiene pruebas: el dominio y la aplicación con unitarias; los conectores con contrato e integración; la UI con vitest en la lógica y Playwright en los flujos.
- [ ] Los cambios del volcado de BD pasan la **prueba de ida y vuelta** (volcar → restaurar → checksums iguales).
- [ ] No se ha roto la regla de dependencias (§4.1).
- [ ] Los textos nuevos están en i18n en `es` (y la clave existe en `en`, aunque sea pendiente de traducir).
- [ ] Si cambia el diseño, el SDD o el ADR está actualizado en el mismo cambio.
- [ ] La animación nueva tiene la variante de movimiento reducido.
- [ ] Si cambia un elemento visual, se ha indicado si cambia la guía y por qué.
- [ ] Si toca la interfaz, sigue la skill `arka-theme` y se ha visto en los dos temas y a 1100 × 720.

---

## 8. Git

- Usa GitHub CLI (`gh`) para consultar issues y PR. Antes de implementar una issue, lee también sus comentarios: `gh issue view NUMERO --comments`.

- Rama por tarea: `feat/<tema>`, `fix/<tema>`, `docs/<tema>`, `refactor/<tema>`.
- Commits con **Conventional Commits** en inglés: `feat(execution): add cancellation to upload phase`.
- Scopes válidos: `domain`, `application`, `infra`, `connectors`, `storage`, `execution`, `scheduler`, `ipc`, `ui`, `topology`, `design-system`, `docs`, `ci`.
- PRs pequeñas, con un solo objetivo. Si tocan la UI, incluyen una captura o un GIF.
- No se hace commit de `arka.db`, `staging/`, `.env`, claves ni volcados de prueba con datos reales.

---

## 9. Nunca

- Guardar secretos en SQLite, en ficheros de configuración o en logs.
- Marcar una ejecución como `Succeeded` sin haber completado `Verifying`.
- Dejar ficheros en `staging/` tras terminar una ejecución (por éxito, fallo o cancelación).
- Hacer I/O desde `domain`, o lógica de negocio desde `app/` o `ui/`.
- Editar a mano `ui/src/bindings.ts`.
- Añadir una dependencia pesada sin justificarla en el PR (y en un ADR si es estructural).
- Animar algo que no comunique un estado, o una animación que ignore el movimiento reducido.
- Borrar versiones de un destino fuera de la retención (fase `Retention` o sincronizador) o del comando explícito `DeleteVersion`.
- Ejecutar la retención tras una ejecución fallida, o borrar una versión protegida (`pinned`) o la más reciente correcta.
- Escribir una versión con su nombre definitivo antes de verificarla, en cualquier destino: siempre verificación en staging → escritura temporal (`.partial`, nombre temporal o subida sin completar) → comprobación → `commit` atómico (ADR-011).
- Hacer fallar una ejecución porque falla una **copia** (solo cuenta el principal), o borrar en el principal una versión que tiene copias pendientes en otro destino.
- Guardar la contraseña de cifrado de un destino fuera del llavero (y en él solo si el usuario lo pide), guardar en claro una identidad `age` o registrar cualquiera de las dos en logs.
- Borrar filas del registro (`versions`, `activity`): las versiones borradas pasan a estado `Deleted` y se conservan como histórico.
- Abrir una conexión de monitorización de contenedores a un servidor en modo `Off` o con la pausa global activa, o llamar a un endpoint de Docker fuera de la lista blanca de solo lectura (ADR-010).
- Persistir métricas de contenedores o leer sus variables de entorno.
