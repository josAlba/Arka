# ADR-012 · El FFI con el sistema operativo, en un crate aparte (`arka-platform`)

- **Estado**: propuesto
- **Fecha**: 2026-11-27
- **Afecta a**: SDD §5.2, §10.13 y §11.7; AGENTS.md §2 y §4.1

## Contexto

El workspace prohíbe `unsafe` (`unsafe_code = "forbid"` en `[workspace.lints]`), y hasta ahora todo lo específico de cada sistema se resolvía con crates que ya ofrecen una API segura (`keyring`, `keepawake`, `objc2-app-kit`…).

Las condiciones de ejecución y el despertar del equipo (§10.13) y las instantáneas VSS (§11.7) necesitan APIs del sistema **sin envoltorio seguro** disponible:

- macOS: `IOPSCopyPowerSourcesInfo` y `IOPMSchedulePowerEvent` (IOKit), `nw_path_monitor` (Network.framework, con *blocks*) y `CWWiFiClient` (CoreWLAN, por el *runtime* de Objective-C);
- Windows: `GetSystemPowerStatus`, `CreateWaitableTimerExW` / `SetWaitableTimer` y la interfaz COM `IVssBackupComponents`, que el crate `windows` no enlaza (se llama por su *vtable*).

## Decisión

Un crate nuevo, `crates/platform` (`arka-platform`), es **el único** donde se permite `unsafe`:

- No usa `[lints] workspace = true`: repite las reglas de Clippy del workspace y añade `undocumented_unsafe_blocks = "deny"` y `unsafe_op_in_unsafe_fn = "deny"`. Cada bloque `unsafe` lleva su comentario `SAFETY:`.
- Expone **funciones seguras con tipos primitivos** (`power_source()`, `network_cost()`, `ssid()`, `schedule_wake(at)`, `cancel_wake()` y `vss::VolumeSnapshot`), como `arka-engines`: no conoce el dominio ni la aplicación.
- Solo lo usa la infraestructura (`HostPowerConditions`, `HostSourceSnapshots`), que lo adapta a los puertos `PowerConditions` y `SourceSnapshots`.
- Dependencias: `objc2` y `block2` en macOS, y `windows` con las *features* de energía, red, hilos, COM y VSS en Windows. Las tres ya estaban en el árbol (`Cargo.lock`).

## Consecuencias

- El resto del workspace sigue sin `unsafe`; revisar el FFI es revisar un solo crate.
- La regla de dependencias no cambia: `infrastructure → platform`, igual que `infrastructure → engines`.
- Lo que solo existe en un sistema se compila tras `cfg` y devuelve `Unknown`/`Unsupported` en los demás, así que la aplicación y la UI siempre reciben una respuesta (Ajustes explica lo que el sistema no permite).
- Las partes puras (rutas dentro de una instantánea, fechas de `FILETIME`) tienen pruebas en todos los sistemas; las llamadas reales se comprueban a mano en cada sistema (no se pueden automatizar: despertar del reposo, VSS con permisos de administrador).
