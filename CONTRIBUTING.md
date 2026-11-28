# Contribuir a Arka

¡Gracias por tu interés! Antes de empezar:

1. Lee **[AGENTS.md](AGENTS.md)**: reglas de arquitectura (DDD + CQRS + hexagonal), convenciones de Rust y de la interfaz, animaciones y definición de "hecho". Se aplican igual a personas y a agentes de IA.
2. El diseño completo está en **[docs/SDD.md](docs/SDD.md)**. Si tu cambio afecta al diseño, actualiza el SDD (o añade un ADR en `docs/adr/`) en el mismo PR.

## Entorno

- Rust stable (`rust-toolchain.toml`), Node LTS y pnpm 12, y Docker para los tests de integración.
- Interfaz con datos simulados: `cd ui && pnpm install && pnpm dev`.
- App completa con datos aislados:

  ```bash
  pnpm --dir ui build
  ARKA_DATA_DIR=/tmp/arka-dev ARKA_SECRETS=memory cargo run -p arka-app --features tauri/custom-protocol
  ```

## Ramas

| Rama | Uso | Protección |
|---|---|---|
| `main` | Versiones publicadas. Cada release es un tag `vX.Y.Z` sobre `main` | Solo se entra por PR desde `develop` (o un `hotfix/…`), con todos los checks en verde |
| `develop` | Integración del trabajo en curso. **Base de todos los PR** | Solo se entra por PR, con todos los checks en verde |

Ninguna de las dos admite *push* directo, *force push* ni borrado.

## Flujo

- Crea tu rama desde `develop` y abre el PR contra `develop`.
- Una rama por cambio (`feat/…`, `fix/…`, `docs/…`) y commits con [Conventional Commits](https://www.conventionalcommits.org/es/) en inglés: `fix(execution): …`.
- PRs pequeños y con un solo objetivo. Si cambia la interfaz, incluye capturas.
- Los bugs se corrigen con **un test que falla antes del arreglo**.

## Licencia

Al contribuir aceptas que tu aportación se publique bajo la licencia [GPL-3.0](LICENSE) del proyecto.
