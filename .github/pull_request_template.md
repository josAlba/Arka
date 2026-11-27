## Qué cambia

<!-- Resumen breve del cambio y del motivo. -->

## Comprobaciones

- [ ] `cargo fmt --all && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace --all-features`
- [ ] `pnpm lint && pnpm typecheck && pnpm test` (en `ui/`), si se ha tocado la interfaz
- [ ] El SDD o un ADR están actualizados si cambia el diseño ([AGENTS.md](../AGENTS.md))
- [ ] Capturas o GIF si hay cambios visuales
