# ADR-010 · Monitorización de contenedores Docker por SSH

- **Estado**: propuesto
- **Fecha**: 2026-11-26
- **Afecta a**: SDD §1.3, §3.1, §6.1, §6.2, §6.8, §6.9, §14.5, §9, §10.5, §11, §13, §14.2, §14.8, §15, §16, §18, §19 y §20

## Contexto

Arka ya mantiene una conexión SSH con los servidores (acceso SFTP sobre `russh`, con verificación TOFU de la huella) y ya muestra su salud en el esquema. Muchos de esos servidores ejecutan sus servicios en **contenedores Docker**, y la pregunta "¿están mis servidores a salvo?" (SDD §2.1) se queda corta si no se ve si los servicios que se copian están en marcha.

Queremos ver, sin instalar nada en los servidores:

- qué contenedores hay en cada servidor, agrupados por proyecto de *compose*;
- su estado (en marcha, reiniciando, detenido, *unhealthy*…);
- su consumo en vivo: CPU, memoria, red y disco;
- todo ello en una **pestaña nueva con vista de esquema**, coherente con la pantalla principal.

## Decisión

1. **Transporte**: se reutiliza `russh`. Por la conexión SSH se abre un canal *direct-streamlocal* hacia el socket de Docker del servidor (`/var/run/docker.sock` por defecto; configurable para Docker *rootless*). Sobre ese canal se habla HTTP/1.1 con la **API de Docker Engine** usando `hyper` 1.x (`client::conn::http1`), que ya está en el árbol de dependencias.
2. **Alternativa**: si el servidor no permite el reenvío de sockets (`AllowStreamLocalForwarding no`), el adaptador cae a un canal `exec` con `docker ps --format '{{json .}}'` y `docker stats --no-stream --format '{{json .}}'`. Las dos implementaciones cumplen el mismo puerto y pasan la misma batería de contrato.
3. **Solo lectura**: el adaptador tiene una lista blanca de endpoints `GET` (`/version`, `/info`, `/containers/json`, `/containers/{id}/json` y `/containers/{id}/stats?stream=false&one-shot=true`). Cualquier otra ruta se rechaza en el propio adaptador. Las variables de entorno de los contenedores **no se leen ni se muestran** (suelen llevar secretos).
4. **Métricas = telemetría**: CPU, memoria, red y E/S se tratan igual que `run://progress`. No son eventos de dominio. El backend guarda en memoria una ventana circular de 10 minutos por contenedor para los *sparklines*. El % de CPU se calcula a partir de dos muestras consecutivas propias (con `one-shot=true` la API no espera a la segunda lectura). **Desde la fase 3 se persiste solo su histórico agregado** (puntos de 1 minuto durante 24 h y de 1 hora durante 30 días, ver las notas de la fase 3): nunca las muestras en bruto, las variables de entorno ni los logs.
5. **Inventario = dominio**: el conjunto de contenedores de cada servidor y su estado sí es dominio. Un agregado `ContainerInventory` (uno por servidor) recibe cada observación y emite eventos **solo en las transiciones** (contenedor descubierto, cambia de estado, pasa a *unhealthy*, entra en bucle de reinicios, desaparece, Docker inaccesible). Esos eventos alimentan el registro de actividad, las notificaciones y el read model de la pestaña.
6. **Acceso nuevo**: `Access::Docker { transport: DockerTransport }`, con `DockerTransport::Ssh { … }` o `DockerTransport::Local { socket }`. Respeta "uno por protocolo". El asistente ofrece reutilizar las credenciales del acceso SFTP si existe.
7. **Activable por servidor, sin conexión permanente**: cada acceso Docker lleva un modo de monitorización que el usuario cambia en cualquier momento:
   - `Off`: Arka **no abre ninguna conexión** con ese servidor para Docker. Se ve el último inventario conocido, marcado como "desactivada".
   - `OnDemand` (**por defecto**): se conecta solo mientras alguien está mirando ese servidor (la pestaña Contenedores visible o su panel abierto) y **cierra la conexión SSH** tras 30 s sin nadie mirando. No hay alertas en segundo plano.
   - `Always`: además de lo anterior, mantiene una comprobación ligera cada 60 s en segundo plano para avisar de caídas. Es la única opción con una conexión recurrente, y se elige de forma explícita.

   Además, un interruptor global en Ajustes ("Pausar la monitorización de contenedores") corta todas las conexiones de Docker sin tocar la configuración de cada servidor.
   **Cadencia** con conexión abierta: 2 s si se está mirando y 60 s en segundo plano (`Always`). Una conexión SSH por servidor, reutilizada, con un máximo de 8 canales concurrentes, y **nunca compartida con las copias**: cerrar la monitorización no afecta a una ejecución en curso.
8. **UI**: nueva *feature* `ui/src/features/containers` con una pestaña **Contenedores** en la barra superior, que dibuja un esquema servidor → proyecto compose → contenedor con React Flow, reutilizando el lienzo, el layout ELK, la capa de partículas y los presets de `motion.ts` del esquema principal (SDD §14.8).
9. **Grupos del usuario**: un agregado `ContainerGroup` permite ordenar los contenedores en grupos propios (con nombre, color, icono y orden), aunque estén en servidores distintos. La pertenencia se guarda con **reglas estables** (nombre, servicio o proyecto compose, o patrón), nunca con el id de Docker, que cambia al recrear un contenedor. Cada contenedor pertenece a un solo grupo: el primero, por orden, cuya regla cumpla. La pestaña se puede ver agrupada por servidor o por grupo (SDD §6.9 y §14.8).

## Alternativas descartadas

| Alternativa | Por qué no |
|---|---|
| `bollard` con su soporte SSH | No se integra con nuestra conexión `russh`, con el llavero ni con la verificación TOFU de la huella; añadiría un segundo camino SSH. |
| Agente en el servidor (cAdvisor, node-exporter, Prometheus) | Exige instalar y mantener software en cada servidor; Arka es "sin agentes". |
| CLI `docker` del Mac con `docker context` por SSH | Depende de tener Docker instalado en el Mac y del `ssh` del sistema; los errores son texto. |
| Solo `docker stats` por `exec` | Interpretar texto es frágil y `--no-stream` tarda ~2 s por llamada. Se mantiene como alternativa, no como camino principal. |
| Persistir todas las muestras | Crecimiento sin límite de `arka.db` sin un caso de uso claro. En la fase 3 se guarda solo el histórico **agregado** (minutos 24 h, horas 30 días). |

## Consecuencias

- **Seguridad**: acceder al socket de Docker equivale a tener `root` en el servidor. La UI lo advierte al configurar el acceso, y la lista blanca de solo lectura limita lo que Arka hace con él.
- **Dependencias**: `hyper` (+ `hyper-util`) pasa a ser dependencia normal de `crates/engines`. Ya estaba en `Cargo.lock` como transitiva de `testcontainers`.
- **Dominio**: nuevo contexto delimitado *Containers*, nuevo `AccessKind::Docker` y nuevos eventos. Un acceso Docker **no** es un recurso de copia en esta fase (`check_access_compatibility` lo rechaza).
- **UI**: la navegación pasa de 4 a 5 secciones. Los estados de los contenedores tienen su propia tabla (SDD §14.8) y no amplían los estados de línea de copia (§14.3).
- **Grupos**: son solo organización, así que no abren conexiones ni cambian nada en los servidores. Necesitan 8 tokens de color nuevos (`--group-1…8`) en `tokens.css`.
- **Pruebas**: batería de contrato para `ContainerProbe` (API y CLI) e integración con `testcontainers` (`docker:dind` + un contenedor `sshd` con el socket montado).
- **Camino futuro**: acciones (reiniciar, parar, ver logs) con confirmación, histórico reducido de métricas y "crear tarea de backup" desde un contenedor `mysql`/`postgres` (`docker exec … mysqldump`).

## Notas de implementación (fase 2)

- **Transporte**: además del login SSH propio y del Docker local, el acceso puede **reutilizar las credenciales SFTP** del servidor (`DockerTransport::SftpCredentials`): mismo usuario, secreto y huella; el acceso SFTP no se puede quitar mientras Docker dependa de él.
- **Lista blanca** (`engines::docker::allowlist`): por la API solo `GET /version`, `GET /info`, `GET /containers/json`, `GET /containers/{id}/json` y `GET /containers/{id}/stats?stream=false&one-shot=true` (id validado en hexadecimal); cualquier otra petición se rechaza antes de salir. Por `exec`, solo líneas de comando fijas (`docker version|info|ps|stats|inspect` con `--format` y la sonda `test -S/-r/-w` del socket); la plantilla de `inspect` excluye `Env` y los modelos ignoran ese campo.
- **Sesiones**: `ContainerProbe::open` devuelve una sesión que mantiene la conexión entre muestras (como mucho 8 canales a la vez); Docker no implementa `HealthProbe`.
- Con `linuxserver/openssh-server` (y en general con `AllowTcpForwarding no`), OpenSSH también prohíbe *direct-streamlocal*: Arka cae a la CLI y lo indica en el nodo ("por la CLI de docker").

## Notas de implementación (fase 3)

Revisión de la decisión 3 ("solo lectura") y de la 4 ("las métricas no se persisten").

- **Acciones del usuario** (RF-32): reiniciar, parar y arrancar (`POST /containers/{id}/restart|stop|start`, con `t=10` al parar o reiniciar) y **ver logs** (`GET /containers/{id}/logs?stdout=1&stderr=1&tail=N&follow=0|1&timestamps=0|1`, `tail` 1–5000). Alternativa por la CLI: `docker start|stop|restart --time 10 <id>` y `docker logs --tail N [--follow] [--timestamps] <id>`.
  - **Dos listas blancas separadas** (`engines::docker::allowlist`): la de solo lectura (`Endpoint`, `CliCommand`) la usa únicamente el cliente del monitor (`DockerClient`); la de acciones (`ActionEndpoint`, `ActionCli`) la usa únicamente `DockerActionClient`, un tipo aparte con su propia conexión. Ningún *endpoint* está en las dos listas y un test lo comprueba: el monitor no puede enviar una acción ni el cliente de acciones una lectura del inventario.
  - En la aplicación, las acciones van por su propio puerto (`ContainerActuator`); el puerto del monitor (`ContainerProbe`/`ContainerSession`) no tiene ningún método que actúe.
  - Reglas: la monitorización del servidor tiene que estar activa (`OnDemand` o `Always`) y sin pausa global (`container_monitoring_off`); parar, reiniciar y arrancar exigen la confirmación con el nombre del contenedor (escrito por el usuario para parar y reiniciar); la acción espera a la **plaza del servidor** (`ServerSlots`), así que nunca coincide con una copia o una restauración de ese servidor; y todo queda en la actividad (categoría `containers`, evento `ContainerActionPerformed`, también si falla). Ver logs no ocupa la plaza (no cambia nada y un `follow` puede durar horas) y se audita como "logs abiertos".
  - Los **logs** viajan por un canal de Tauri hasta el visor: nunca se guardan ni se escriben en el log de la app.
- **Histórico reducido de métricas**: el monitor agrega cada muestra en puntos de **1 minuto** (media y máximo de CPU y memoria, límite de memoria y medias de red y E/S) que se guardan 24 h, y cada minuto cerrado se funde en su punto de **1 hora** (media ponderada y máximos), que se guarda 30 días. Tabla `container_metrics` (migración `0011`), por **nombre** de contenedor (sobrevive a las recreaciones); la purga corre como mucho una vez por hora. Solo hay histórico con alguien mirando (cada 2 s) o con el modo `Always`, que ahora toma también `stats` en su comprobación de cada 60 s.
- **Copias desde contenedores de BD** (RF-33): ver SDD §6.3 (`DbContainer`) y §11.2. El volcado corre **dentro del contenedor** con `docker exec -i <contenedor> sh -c <guion>` por SSH (o en este Mac): `mysqldump`/`mariadb-dump` o `pg_dump`, y la restauración con `mysql`/`mariadb` o `psql`. La contraseña la da el usuario (al llavero) y viaja como primera línea de la entrada estándar: nunca en una línea de comandos y **nunca se leen las variables de entorno del contenedor**. Es una tercera lista cerrada (`engines::docker::db_exec`): solo esos guiones fijos, con los valores entre comillas simples y el nombre del contenedor validado. Requiere la CLI `docker` en el servidor.
