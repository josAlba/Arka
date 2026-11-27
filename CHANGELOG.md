# Changelog

Todos los cambios relevantes de Arka se documentan en este fichero.
El formato sigue [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/) y el proyecto usa [versionado semántico](https://semver.org/lang/es/).

## [Unreleased]

## [0.1.0] — sin publicar

Primera versión (MVP).

### Añadido
- **Esquema vivo** de servidores conectados a este equipo, con el estado de cada copia expresado por el color y la animación de su línea (copiando, al día, pendiente, aviso, error, sin conexión y desactivada).
- **Grupos de servidores**: contenedores en el esquema con acciones de grupo, plegado, arrastrar y soltar, y filtros en Tareas, Registro y Servidores.
- **Copias de MySQL/MariaDB** con volcado nativo y transacción consistente (sin `mysqldump`), incluidas vistas, rutinas, triggers y eventos, y selección de tablas con exclusión de datos.
- **Copias de ficheros** por SFTP o desde una carpeta local, con filtros *glob* y compresión en *streaming*.
- **Versiones `.zip` verificadas** (CRC + SHA-256, `manifest.json` y escritura atómica) en un repositorio local.
- **Retención**: últimas N, últimos D días, GFS por hora local, espacio máximo, mínimo garantizado y versiones protegidas. Una copia fallida nunca borra versiones.
- **Tareas programadas** (cron, intervalo o selector visual) con recuperación de ejecuciones perdidas, ejecución en paralelo con límites, reintentos con *back-off* y límite de tiempo por copia.
- **Registro** de copias y de actividad, mapa de calor de 12 semanas, detalle de ejecución con el cronograma de fases y un log por ejecución con rotación.
- **Seguridad**: contraseñas en el almacén seguro del sistema (llavero de macOS o Administrador de credenciales de Windows) y verificación de la huella SSH (TOFU).
- **Integración con el sistema**: icono en la barra de menús o la bandeja, inicio con la sesión, anti-reposo durante las copias y "Mostrar en Finder" o "Mostrar en el Explorador".
- Instaladores para **macOS** (`.dmg` universal) y **Windows** (`.exe`).

[Unreleased]: https://github.com/josAlba/Arka/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/josAlba/Arka/releases/tag/v0.1.0
