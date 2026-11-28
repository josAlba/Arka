# Seguridad

Arka maneja credenciales de servidores y copias de bases de datos, así que los problemas de seguridad se tratan con prioridad.

**No abras un issue público** para una vulnerabilidad. Usa [Report a vulnerability](https://github.com/josAlba/Arka/security/advisories/new) (avisos privados de GitHub) con una descripción, los pasos para reproducirla y su impacto.

Medidas actuales: contraseñas solo en el almacén seguro del sistema, verificación de la huella SSH (TOFU), logs sin credenciales, versiones verificadas con SHA-256 y *capabilities* mínimas de Tauri. Detalle en [docs/SDD.md §16](docs/SDD.md).
