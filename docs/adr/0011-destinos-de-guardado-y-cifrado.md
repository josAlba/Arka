# ADR-011 · Destinos de guardado múltiples y cifrado por contraseña

- **Estado**: aceptado (implementado en las oleadas 2B-dest, 2B-transfer, 2B-quota y 2B-crypt)
- **Fecha**: 2026-11-26
- **Sustituye**: RF-24 (cifrado AES-256 dentro del zip) y RF-26 (réplica SFTP/S3 en la fase 4)
- **Afecta a**: SDD §1, §1.3, §2.3, §3.1, §4, §5.3, §6, §7, §8.1, §9, §10, §11, §12, §13, §14.3, §14.4, §14.5, §15, §16, §18, §19 y §20; AGENTS.md §1, §4.4 y §9

## Contexto

Hasta la v0.3, Arka guarda cada versión en **un único repositorio local** (una carpeta de este Mac o de un disco montado). Esto deja tres huecos:

1. **Todo está en una máquina.** Si el Mac o su disco fallan, se pierden las copias y sus originales a la vez (riesgo ya listado en el SDD §20).
2. **Los soportes no se distinguen.** Un pendrive que se conecta los viernes, un disco externo, un NAS de la oficina, un servidor SFTP, un bucket de S3 o R2 o una carpeta de Google Drive se usan de forma muy distinta. El esquema no los muestra y Arka no sabe tratar un soporte que aparece y desaparece.
3. **Las copias están en claro.** Un pendrive perdido o un bucket mal configurado exponen bases de datos enteras. El cifrado (RF-24) estaba previsto solo como AES dentro del zip y para la fase 3.

Queremos configurar **varios puntos de guardado** por tarea, verlos en el esquema con su icono y poder **cifrar con contraseña** cualquiera de ellos, ya sea local o externo.

## Decisión

### 1. Nuevo concepto: `Destination` (destino de guardado)

Es un agregado nuevo en un contexto nuevo, **Storage**. Cada destino tiene nombre, tipo, ubicación, estado de conexión y, opcionalmente, cifrado.

| Familia | Tipo (`DestinationKind`) | Cómo se accede | Icono |
|---|---|---|---|
| **Volumen** (sistema de ficheros montado en el Mac) | `ThisMac` · carpeta del disco interno | `tokio::fs` | silueta del Mac |
| | `ExternalDisk` · disco USB/Thunderbolt | `tokio::fs` | `hard-drive` |
| | `UsbStick` · pendrive o tarjeta | `tokio::fs` | `usb` |
| | `NetworkShare` · NAS por SMB/NFS/AFP | volumen montado; Arka puede montarlo (`smb://…`) con la contraseña del llavero | `server` + rótulo "NAS" |
| **Remoto** | `Sftp` | `russh` + `russh-sftp` (mismo código y TOFU que el conector de origen) | `server` + flecha |
| | `Ftp` (FTP/FTPS) | `suppaftp` | `server` + flecha (candado abierto si no hay TLS) |
| | `WebDav` (incluye Nextcloud) | `opendal` | `globe` |
| | `S3Compatible { provider }`: Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, MinIO u otro | `opendal` (endpoint, región, bucket, prefijo y claves) | `cloud` + nombre del proveedor |
| | `GoogleDrive` · `Dropbox` · `OneDrive` | `opendal` con OAuth 2 | `cloud` + nombre del proveedor |

- Los **volúmenes** se identifican por el **UUID del volumen** y una ruta relativa, nunca por `/Volumes/<nombre>`, que cambia ("Backup", "Backup 1"…). El tipo se **detecta** con DiskArbitration (interno, externo, extraíble o de red) y el usuario puede corregirlo.
- Un NAS se puede dar de alta como volumen de red (`NetworkShare`) o como servidor SFTP; son dos tipos distintos con el mismo icono base.
- Los logotipos de marca no se dibujan: se usa un icono genérico por familia y el nombre del proveedor en texto.

### 2. Este Mac sigue siendo el taller; los destinos son donde se guarda

Cada versión se **construye y se verifica en el staging del Mac**, como hasta ahora. Después se **entrega** a los destinos de la tarea. El pipeline gana una fase:

```
Preparing → Extracting → Compressing → Verifying → Storing → Cataloging → Retention → Cleanup
```

`Storing` escribe la versión en cada destino de forma atómica (ver §4), cifrándola en *streaming* si el destino lo pide, y comprueba lo escrito.

### 3. Tarea → destinos: uno principal y copias

Cada `BackupPlan` tiene `targets: NonEmpty<PlanTarget>`, y cada `PlanTarget` lleva `{ destination, role, retention }`.

- **Exactamente un `Primary`.** La ejecución solo es `Succeeded` si la copia del principal se ha escrito y verificado. Si el principal no está disponible al empezar (disco desconectado, NAS apagado), la ejecución falla con `Permanent(DestinationUnavailable)`, igual que hoy con el repositorio.
- **Cero o más `Copy`.** Se entregan en la misma ejecución si el destino está disponible. Si no lo está (el pendrive no está enchufado), la copia queda **pendiente** y la ejecución termina igualmente `Succeeded`, con el aviso "1 copia pendiente". Un fallo en una copia nunca convierte la ejecución en `Failed`.
- **Sincronizador**: un componente de infraestructura entrega las copias pendientes **leyendo desde el principal** cuando el destino vuelve (al montarse el volumen, al recuperar la red o con reintentos con *backoff*). Así no queda nada en staging (AGENTS §9).
- **Por defecto** existe un único destino, *Este Mac* (`~/ArkaBackups`), que es el principal de todas las tareas. Con esa configuración Arka se comporta exactamente como en la v0.3.

### 4. Escritura atómica según el destino

Ninguna versión es visible con su nombre definitivo antes de estar completa y comprobada (RNF-04):

| Destino | Escritura | Comprobación |
|---|---|---|
| Volumen | `<nombre>.partial` → *rename* atómico | relectura y SHA-256 |
| SFTP | nombre temporal → `posix-rename@openssh.com` (o `rename`) | tamaño + SHA-256 por `exec sha256sum` si está permitido; si no, tamaño |
| FTP/FTPS | nombre temporal → `RNFR`/`RNTO` | tamaño (`SIZE`) |
| WebDAV | nombre temporal → `MOVE` (`Overwrite: F`) | tamaño |
| S3 / R2 / B2… | *multipart upload*: el objeto no existe hasta `CompleteMultipartUpload` | SHA-256 firmado de cada parte; `x-amz-checksum-sha256` del objeto si se sube en un `PutObject` (ver la enmienda) |
| Drive / Dropbox / OneDrive | sesión de subida reanudable: el fichero aparece al completarla | hash del proveedor (`sha256Checksum`, `content_hash`, `quickXorHash`) frente al calculado en local |

Todo se abstrae en un puerto pequeño, **`DestinationStore`** (`begin` → `write` → `commit` / `abort`, `stat`, `open`, `delete`, `list`, `space`), con una **única batería de pruebas de contrato** que pasan todas las implementaciones (LSP). El actual `VersionStore` se divide en `StagingArea` (staging del Mac) y la implementación de volumen de `DestinationStore`.

### 5. Cada destino se describe a sí mismo

Cada destino replica la estructura del SDD §12 (`<servidor>/<tarea>/<versión>.zip` + `.sha256`) y lleva su `.arka-repository.json` (id del destino, formato y datos públicos de cifrado). `RebuildCatalog` funciona por destino (ADR-009): con solo el pendrive y su contraseña se recupera todo.

### 6. Retención por destino

- Cada `PlanTarget` puede tener **su propia retención** (por ejemplo, 7 copias en el Mac y GFS en R2) o heredar la de la tarea.
- El `RetentionEvaluator` no cambia: se aplica por cada par (tarea, destino) con las copias de ese destino.
- Reglas nuevas, además de las del SDD §7.2:
  - la copia de una versión en el **principal** no se borra mientras haya copias **pendientes** de esa versión en otro destino, porque es su origen;
  - en un destino desconectado, la retención queda pendiente y se aplica al volver;
  - proteger una versión (`pinned`) la protege en **todos** los destinos.

### 7. Cifrado con contraseña por destino (`age`)

Cualquier destino, local o remoto, puede **cifrar sus copias con contraseña**. Se usa el formato [`age`](https://age-encryption.org) (crate `age`), en *streaming*:

1. Al activar el cifrado, Arka genera una **identidad X25519** para ese destino y la guarda **cifrada con la contraseña** (scrypt) en el propio destino, en `.arka-keys/identity.age`. La clave pública (*recipient*) se guarda en `arka.db` y en `.arka-repository.json`.
2. Cada versión se cifra **con la clave pública** al entregarla: `2026-11-26_031500.zip.age`. **Las copias programadas no necesitan la contraseña**, y el Mac no guarda ningún secreto que permita descifrarlas.
3. **Descifrar** (restaurar, verificación profunda o `RebuildCatalog` de los contenidos) pide la contraseña. El usuario puede marcar "Recordar en el llavero", desactivado por defecto.
4. **Cambiar la contraseña** solo vuelve a cifrar `identity.age`: las versiones no se tocan. **Rotar la clave** (si se cree comprometida) crea una identidad nueva para las versiones siguientes; las anteriores siguen con la suya, que se conserva cifrada con la contraseña nueva.
5. **Sin Arka también se puede recuperar**: `age -d .arka-keys/identity.age > id.txt` y `age -d -i id.txt versión.zip.age > versión.zip`. Se documenta en la "hoja de recuperación" imprimible que el asistente ofrece al activar el cifrado.
6. **Integridad sin contraseña**: el `.sha256` es del fichero cifrado, así que la verificación periódica (RF-22) funciona sin pedir nada. El manifiesto y el contenido van dentro del cifrado.
7. **Contraseña perdida = copias perdidas.** El asistente lo dice claramente, pide la contraseña dos veces, exige una fortaleza mínima y ofrece la hoja de recuperación.
8. El asistente **preselecciona el cifrado** en pendrives, discos externos y destinos en la nube, y lo deja opcional en *Este Mac* y en el NAS.

El staging del Mac contiene la versión en claro durante la ejecución (con permisos `0700`) y se borra siempre en `Cleanup`.

**Precisiones de la implementación (2B-crypt, SDD §6.11 y §16.1)**:

- Los ficheros propios de Arka en un destino viven en `.arka/` (`.arka/keys/identity.age`, `.arka/keys/identity.recovery.age`, `.arka/keys/recipients.txt`, `.arka/config/…` y `.arka/catalog.json`), no en `.arka-keys/`; la clave pública va en `recipients.txt` (formato de destinatarios de `age`) y no en `.arka-repository.json`, que se escribe una sola vez.
- La identidad de un destino es **un fichero de identidades con todas sus claves** (la más nueva primero): rotar añade una clave y la vuelve a sellar con la contraseña; la CLI abre cualquier copia antigua con ese fichero.
- La **clave de recuperación** (24 palabras BIP-39) sella una segunda copia de la identidad con scrypt, como una contraseña; rotar la clave también la renueva.
- Leer una copia cifrada (restaurar, explorar, transferir con otra clave, entregar una copia pendiente desde un principal cifrado) necesita el destino **desbloqueado**: la identidad abierta se guarda en memoria 30 minutos desde su último uso, o se abre con la contraseña si el usuario pidió recordarla en el llavero. Lo bloqueado responde `destination_locked` y la UI pide la contraseña.
- Dependencias: solo `age` (ya estaba por la exportación de la configuración) y `getrandom` 0.2 (ya en el árbol a través de `age`) para la clave de recuperación.

### 8. Conexión y estado de los destinos

- Un puerto **`VolumeWatcher`** (DiskArbitration) avisa al montar y desmontar volúmenes. Al enchufar un pendrive conocido, su nodo aparece en el esquema y el sincronizador entrega lo pendiente.
- **Expulsar** desde Arka espera a que terminen las escrituras en curso. Si se arranca a mitad de escritura, el `.partial` huérfano se borra en el siguiente montaje.
- **Sistemas de ficheros**: si un volumen es FAT32 y la versión supera 4 GB, la entrega falla con un mensaje accionable ("El pendrive usa FAT32 (máx. 4 GB por fichero) → formatéalo en exFAT o APFS"). Un volumen de solo lectura se rechaza al darlo de alta.
- **Espacio**: se comprueba antes de entregar (`statfs` en volúmenes, cuota del proveedor en Drive/Dropbox/OneDrive; S3/R2 no tienen límite y no se comprueba).
- **Credenciales**: contraseñas, claves de S3/R2 y contraseñas de SMB en el llavero (`SecretRef`). Drive, Dropbox y OneDrive usan OAuth 2 con PKCE y redirección a `127.0.0.1`; el *refresh token* va al llavero y se pide el alcance mínimo (en Drive, `drive.file`: Arka solo ve lo que crea).

### 9. Esquema

- Aparece una **cuarta columna** a la derecha del Mac: **servidores → recursos → Este Mac → destinos**. El destino *Este Mac* se dibuja dentro del propio nodo del Mac, así que con la configuración por defecto el esquema no cambia.
- Cada nodo de destino lleva el **icono de su tipo**, el nombre, un candado si cifra, el anillo de espacio (o la cuota), las versiones guardadas, la última entrega y las copias pendientes.
- Las líneas Mac → destino **reutilizan los estados del SDD §14.3** sin inventar ninguno: *Copiando* (entregando, con partículas), *Al día*, *Pendiente*, *Aviso*, *Error* y *Sin conexión* (destino desconectado, con "desconectado desde…" y el número de copias pendientes).
- Al enchufar un volumen, su nodo entra con `spring.soft` y su línea se dibuja con `draw`; al desconectarlo, la línea pasa a *Sin conexión* con `stateCrossfade`. Con movimiento reducido, solo *fades*.

## Alternativas descartadas

| Alternativa | Por qué no |
|---|---|
| AES dentro del zip (WinZip AES, el RF-24 anterior) | Deja a la vista los nombres y tamaños de cada entrada y el manifiesto; el soporte de escritura del crate `zip` no está asegurado; y obliga a tener la contraseña en cada copia programada. |
| Cifrar con la contraseña directamente (`age` con scrypt por versión) | Las copias programadas necesitarían la contraseña siempre disponible en el llavero. Con la identidad protegida por contraseña, cifrar solo necesita la clave pública. |
| Herramientas externas (`rclone`, `restic`) | Dependencia de un binario externo; los errores llegan como texto y no se integran con el llavero, el progreso ni las pruebas de contrato. `restic` además cambia el formato del repositorio (ADR-009). |
| Un SDK por proveedor (`aws-sdk-s3`, clientes propios de Drive…) | Muy pesado y un adaptador por servicio. `opendal` da una API única. Si sus servicios de Drive u OneDrive no fueran lo bastante maduros en la fase 4, se escribe un cliente propio sobre `reqwest` solo para ese servicio. |
| Varios destinos "iguales" sin principal | No habría una regla clara de cuándo una ejecución es correcta ni un origen para entregar las copias pendientes. |
| Mantener las copias pendientes en staging | Rompe "no dejar nada en staging" y llena el disco del Mac si el pendrive tarda semanas en volver. |

## Consecuencias

- **Dominio**: nuevo contexto *Storage* (agregado `Destination`), `PlanTarget` en `BackupPlan`, copias por destino en `BackupVersion` y la fase `Storing` en `RunPhase`. Eventos nuevos: `DestinationAdded`, `DestinationUpdated`, `DestinationRemoved`, `DestinationConnected`, `DestinationDisconnected`, `DestinationEncryptionEnabled`, `DestinationEncryptionDisabled`, `DestinationPasswordChanged`, `DestinationKeyRotated`, `VersionCopyStored`, `VersionCopyPending`, `VersionCopyFailed` y `VersionCopyDeleted`.
- **Código actual**: `VersionStore` se divide en `StagingArea` y `DestinationStore`, y `RunPhase` gana `Storing`. Las tareas existentes migran con un único destino principal *Este Mac* apuntando al repositorio actual.
- **Dependencias**: `age` (cifrado) y `opendal` (S3/R2/B2, WebDAV, Drive, Dropbox y OneDrive), con solo los *features* necesarios. SFTP y FTP reutilizan `russh-sftp` y `suppaftp`.
- **Seguridad**: Arka nunca guarda en claro la contraseña de cifrado; solo, si el usuario lo pide, en el llavero. Una contraseña perdida no se puede recuperar. Los nombres de servidores y tareas siguen visibles en las carpetas del destino (pregunta abierta en el SDD §20).
- **UI**: pantalla y asistente de **Destinos**, cuarta columna del esquema, iconos nuevos e indicador de copias pendientes. Los estados de línea no cambian.
- **Pruebas**: batería de contrato de `DestinationStore` (volumen en `tempfile`, SFTP `atmoz/sftp`, FTP, WebDAV y MinIO con `testcontainers`; Drive/Dropbox/OneDrive con *fakes* HTTP), ida y vuelta del cifrado (cifrar → descifrar con la contraseña y con la CLI `age` → mismos hashes), y propiedades de la retención por destino.
- **Fases**: volúmenes (disco externo, pendrive y NAS), SFTP, FTP y cifrado en la fase 2; S3-compatible (S3, R2, B2, MinIO) y WebDAV en la fase 3; Google Drive, Dropbox y OneDrive en la fase 4.

## Enmienda (oleada 3-cloud, 2026-11-28): S3 y WebDAV sin `opendal`

**Decisión**: los destinos S3-compatibles y WebDAV se implementan con un cliente propio y pequeño en `arka_engines::cloud` (HTTP/1.1 con `hyper` + `rustls`/`ring`, la misma pila que ya usan los motores de Docker y FTPS), y **no** con `opendal`.

**Por qué** (se evaluó `opendal` 0.59.5 con `services-s3` y `services-webdav`):

1. **Le faltan dos cosas que el diseño exige**: no expone `ListMultipartUploads` / `AbortMultipartUpload` sobre subidas ajenas (§11.4: `remove_orphans` aborta las subidas que dejó un cierre a medias, que S3 cobra aunque no se vean) ni la cuota de WebDAV (`quota-available-bytes` / `quota-used-bytes`, RFC 4331, §10.9). Para ambas habría hecho falta firmar y enviar peticiones propias igualmente.
2. **Peso**: unas 200 crates más en el árbol (`reqsign`, `ctor`, su capa de transporte `reqwest` con una segunda configuración de `rustls`). El cliente propio no añade **ninguna** crate nueva: usa `hyper`, `hyper-util`, `http-body-util`, `tokio-rustls`, `webpki-roots`, `sha2`, `base64` y `quick-xml`, que ya estaban.
3. **Control**: clasificación exacta de los errores (`401/403` → credenciales, `404` del bucket → permanente, `5xx`/`429`/tiempos → transitorio con reintentos), el progreso por parte, la cancelación entre partes y la honestidad del `checksum()` dependen de detalles del protocolo que una capa genérica oculta.

**Qué hace el cliente** (§11.4):

| Destino | Escritura atómica | Integridad |
|---|---|---|
| S3 / R2 / B2 / Wasabi / MinIO | hasta 8 MiB, un `PutObject`; por encima, *multipart* (partes de 8 MiB o más, 3 en paralelo, abortada si falla o se cancela): el objeto no existe hasta `CompleteMultipartUpload` | cada cuerpo va firmado con su SHA-256 (`x-amz-content-sha256`, Signature V4), que el servicio comprueba; un `PutObject` envía además `x-amz-checksum-sha256` y `checksum()` lo devuelve si el proveedor lo guarda. Un objeto *multipart* no tiene SHA-256 del objeto entero: `checksum()` responde `None` y valen la firma por parte, la compleción atómica y el tamaño |
| WebDAV | `PUT` a `.<nombre>.arka-<id>.partial` → `MOVE` con `Overwrite: F` | tamaño (`PROPFIND`); `checksum()` = `None` |

Las fases y el resto de la decisión no cambian. Si en la fase 4 se necesitan Drive, Dropbox u OneDrive, se volverá a evaluar `opendal` para ellos (OAuth y sesiones reanudables) frente a clientes propios sobre esta misma pila.
