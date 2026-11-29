# ADR-013 · Copias incrementales deduplicadas y límite de ancho de banda

- **Estado**: aceptado (2026-11-29)
- **Fecha**: 2026-11-28
- **Adelanta**: "Ficheros incrementales por hash" y "límite de ancho de banda" de la fase 4 (SDD §2.3 y §19)
- **Formato**: [`docs/format/arka-dedup-1.md`](../format/arka-dedup-1.md) (normativo)
- **Afecta a**: SDD §1.2, §1.3, §2.3, §3.1, §4, §6.3, §6.5, §6.11, §7, §9, §10, §11.1, §12, §13, §14, §15, §16, §18, §19 y §20; AGENTS.md §2, §4.1 y §4.4

## Contexto

Hoy cada versión de una tarea de ficheros es un **zip completo** (SDD §12.2). Es sencillo y cualquiera lo abre, pero con orígenes grandes que cambian poco es muy caro:

1. **Espacio**: 30 versiones diarias de una carpeta de 200 GB ocupan del orden de 6 TB aunque solo cambien unos pocos MB al día. La retención obliga a elegir entre historial y espacio.
2. **Red y tiempo**: cada copia descarga del servidor **todos** los ficheros y sube a cada destino remoto el zip entero. Por SFTP o a S3 eso son horas por copia y, en la nube, coste de tráfico.
3. **Ancho de banda**: una copia o una entrega puede saturar la conexión de la oficina en horario de trabajo y no hay forma de limitarla.

El índice de cada versión (`index.sqlite`, §12.3) ya guarda el SHA-256 de cada fichero y se diseñó como "la base de los ficheros incrementales por hash de la fase 4". El usuario ha elegido la opción completa: **almacenamiento deduplicado por contenido**, como restic o borg, en todos los tipos de destino, con cifrado `age` y sin perder ninguna garantía de ADR-009 y ADR-011.

## Decisión

### 1. Modo de copia por tarea

Las tareas de **ficheros** eligen su **modo de copia** (`VersionFormat`):

| Modo | Qué guarda | Por defecto |
|---|---|---|
| **Copia completa (zip)** (`Zip`) | Un `.zip` por versión con su manifiesto y su índice (§12.2). Lo de hoy | ✓ |
| **Incremental deduplicada** (`Dedup`) | Un **árbol de la versión** que nombra **fragmentos** guardados una sola vez en **paquetes** compartidos por todas las tareas deduplicadas del destino | |

- El modo vive en `BackupOptions.format` y es un invariante de `BackupPlan`: `Dedup` exige `Source::Files` (`DomainError::FormatNotSupportedBySource`).
- **Las copias de bases de datos siguen en zip** en esta decisión:
  - el volcado ya se comprime un ~85 % y la mayoría de las BD de un servidor web son pequeñas;
  - el restaurador, el explorador de datos (§14.13) y la prueba de restauración leen un `.sql` en *streaming* desde un zip y funcionan hoy;
  - pero un volcado grande que cambia poco **sí** se deduplica bien con troceado por contenido (un `INSERT` cambiado solo desplaza bytes locales). Por eso el lector de versiones se generaliza ya (`VersionReader`, punto 7) y la deduplicación de volcados queda para más adelante, tras medir con volcados reales: el `.sql` del staging se trocea como un fichero más y el `.sql` se reconstruye en *streaming* al restaurar o explorar.
- Cambiar el modo de una tarea solo afecta a las versiones **siguientes** (`PlanFormatChanged`); las anteriores siguen siendo zip y válidas, y la retención las cuenta juntas (son versiones de la misma tarea).
- El asistente propone el modo incremental cuando el origen supera 5 GB o 10 000 ficheros (§14.4), pero no lo elige solo.

**Qué cambia y qué no**, por función:

| Función | Con `Dedup` |
|---|---|
| `.arkaignore`, *globs*, volúmenes de origen, scripts, condiciones, VSS | Igual: deciden qué se lista y se lee |
| Programación, reintentos, cancelación, salto con el volumen ausente | Igual |
| Fases de la ejecución | Las mismas, con otro contenido (punto 9) |
| Índice de la versión (§12.3) | **Es** la versión (el árbol, formato 3). Informe, búsqueda y comparación funcionan sin cambios |
| Restaurar (§10.7), "Versiones en las copias" (§14.12) | Leen fragmentos en vez de entradas del zip; restaurar una selección solo descarga los paquetes necesarios |
| Prueba de restauración (§10.11) | Igual, con la muestra leída de los fragmentos |
| Verificación periódica (§10.8) | Comprueba árboles, la lista de paquetes y una **muestra rotatoria** de paquetes (punto 7) |
| Retención (§7), protegidas, `min_keep` | Igual; borrar una versión borra su árbol y la **compactación** libera el espacio (punto 5) |
| Espacio máximo del destino (§6.11.3) | Cuenta el espacio **físico**; libera teniendo en cuenta los fragmentos compartidos (punto 5) |
| Copias pendientes y transferencias | Envían **solo los fragmentos que le faltan** al destino (punto 6) |
| Cifrado `age` por destino | Igual: copias programadas sin contraseña (punto 4) |
| `RebuildCatalog` y "Recuperar Arka" | Leen los árboles; la caché del índice se reconstruye (punto 7) |
| Explorador de datos (§14.13) | Sin cambios: solo trabaja con versiones de BD, que siguen en zip |
| Recuperar sin Arka | Ya no basta con descomprimir: formato abierto documentado y la CLI `arka-restore` (punto 8) |

### 2. Formato del repositorio en cada destino

El formato completo está en [`docs/format/arka-dedup-1.md`](../format/arka-dedup-1.md). Resumen de las decisiones:

- **Troceado por contenido: FastCDC** (2020, normalización de nivel 2) con **512 KiB / 1 MiB / 8 MiB** (mínimo / medio / máximo).
  - *Frente a bloques de tamaño fijo*: insertar un byte al principio de un fichero cambiaría todos los bloques; con cortes por contenido solo cambian uno o dos fragmentos. Los ficheros que más importan (PDF, ofimática, *dumps*, imágenes de disco, ficheros de log que crecen) cambian así.
  - *Tamaños*: los de restic, probados con repositorios de varios TB. Con 1 MiB de media, 1 TB son ~1 millón de fragmentos y un índice de ~60 MB, que cabe en la caché local. Un tamaño medio menor deduplica algo mejor y multiplica el índice; uno mayor deduplica peor los ficheros medianos.
  - Un fichero de hasta 512 KiB es **un único fragmento**: los ficheros pequeños se deduplican enteros (dos copias de `logo.png` en sitios distintos se guardan una vez).
  - La **tabla *gear* se deriva de la clave** de deduplicación (punto 4): los puntos de corte de un fichero conocido no se pueden predecir sin la clave.
- **Id del fragmento: `HMAC-SHA256(id_key, fragmento)`** (32 bytes).
  - *SHA-256 y no BLAKE3*: todo Arka usa SHA-256 (versiones, `.sha256`, índice, transferencias); `sha2` ya está en el árbol y usa las instrucciones SHA de Apple Silicon y de los x86 modernos (≥ 1,5 GB/s por núcleo, por encima de lo que da cualquier destino o servidor remoto); BLAKE3 sería una dependencia nueva para ganar velocidad donde no está el cuello de botella. El *hash* corre en `spawn_blocking`, en paralelo con la lectura.
  - *Con clave siempre* (también en destinos sin cifrar): un único camino de código, y quien tenga un destino no puede comprobar si contiene un fichero conocido calculando su SHA-256 (punto 4).
- **Compresión por fragmento: zstd nivel 3** (el crate `zstd` ya está en el árbol, por el *feature* `zstd` de `zip`). Si comprimir no ahorra un 3 %, el fragmento se guarda tal cual (JPEG, vídeo, zips).
- **Paquetes**: los fragmentos nuevos se agrupan en paquetes de **32 MiB** (64 MiB como máximo; el último de cada escritura puede ser menor). Así 1 TB son ~30 000 objetos, no un millón. Cada paquete lleva al final su propia tabla (id, posición y tamaños de cada fragmento) y su **nombre es el SHA-256 del fichero guardado** (después de cifrarlo): cualquiera puede comprobarlo sin clave ni contraseña.
- **Índice**: la unión de los **segmentos** `index/*.idx` (uno por escritura; la compactación los consolida). Dice, para cada fragmento, en qué paquete está. Si se pierden, se reconstruye desde las tablas de los paquetes.
- **Árbol de la versión**: el `index.sqlite` de §12.3 en **formato 3**, con la lista de fragmentos de cada fichero (`files.chunks`), comprimido con zstd: `<servidor>/<tarea>/<versión>.tree.zst` (`.tree.zst.age` si cifra) con su `.sha256`. **Es la versión**: un árbol presente en el destino es una versión confirmada.
  - *Frente a árboles por carpeta (Merkle, como restic)*: reutilizar el índice de §12.3 mantiene sin cambios el informe, la búsqueda, la comparación, `RebuildCatalog` y la selección de la restauración. El coste es que cada versión guarda la lista completa de ficheros: ~80 bytes por fichero comprimidos, porque el SHA-256 del fichero y el id de su fragmento no se comprimen (un origen de 1 millón de ficheros, ~80 MB por versión; uno típico de 50 000, ~4 MB). Es del mismo orden que el índice de al lado que ya guardan las versiones zip, y despreciable frente a los datos. Los árboles por carpeta quedan como posible formato 2.
- **Dónde**: `.arka/dedup/` dentro de la raíz del destino, junto a las carpetas `<servidor>/<tarea>/` de las versiones zip de otras tareas, que no cambian. Los árboles van en la carpeta de su tarea, como los zip, para que el destino siga siendo legible por tarea.

### 3. Escritura atómica y cierres a mitad

**Ningún árbol es visible con su nombre definitivo hasta que todo lo que nombra está escrito y comprobado** (RNF-04, AGENTS §9). Orden de una escritura en un destino:

1. **Paquetes**: cada uno se construye en el staging, se **verifica** (se relee la tabla, se descomprime cada fragmento y se comprueba su HMAC), se cifra si el destino lo pide, se calcula su nombre y se sube con la escritura atómica del destino.
2. **Segmento del índice** con esos paquetes.
3. **Comprobación de presencia**: `stat` de los paquetes subidos (en S3 y WebDAV, una sola lista del prefijo) para confirmar tamaño y existencia antes de confirmar. Cubre a los proveedores que no garantizan lectura tras escritura.
4. `.sha256` del árbol y después el **árbol** (punto de confirmación).

| Destino | Objeto atómico | Notas |
|---|---|---|
| Volumen | `<nombre>.partial` → `fsync` del fichero → *rename* → `fsync` de la carpeta | El árbol no se renombra hasta que sus paquetes están en disco |
| SFTP | temporal → `fsync@openssh.com` si existe → `posix-rename@openssh.com` | Igual que las versiones zip |
| FTP/FTPS | temporal → `RNFR`/`RNTO` | Igual; el tamaño se comprueba con `SIZE` |
| S3 y compatibles | `PutObject` (≤ 8 MiB) o *multipart* (un paquete de 32 MiB son 4 partes) | Igual que ADR-011; no existe hasta `CompleteMultipartUpload` |
| WebDAV | `.<nombre>.arka-<id>.partial` → `MOVE` (`Overwrite: F`) | Igual |

**Cierres a mitad** (y los arreglos que los cubren):

| Cuándo se corta | Qué queda | Quién lo limpia |
|---|---|---|
| Subiendo un paquete | un temporal o una subida *multipart* sin terminar | `remove_orphans`, ampliado a `.arka/dedup/packs/` e `index/` (incluido el aborto de las subidas S3 de más de 15 min) |
| Con paquetes subidos y sin su segmento | paquetes que ningún segmento nombra | la compactación los borra si tienen más de **24 h** |
| Con segmento y sin árbol | fragmentos indexados que ningún árbol usa | la compactación (son basura normal) |
| Con el árbol escrito y sin catalogar | una versión confirmada que el registro no conoce | al arrancar se **adopta**, como un zip confirmado (§10.1); si no, `RebuildCatalog` |
| Compactando | duplicados en el índice o paquetes sin segmento | el orden de la compactación (punto 5) garantiza que nunca falta nada |

La **caché local del índice** (punto 7) marca los fragmentos de una escritura como *sin confirmar* hasta que su segmento está en el destino; al abrir, se descarta lo no confirmado. Así una ejecución nunca deduplica contra fragmentos de un paquete que la compactación podría borrar.

**Un solo escritor**: el candado `DestinationLocks` (ya compartido por el sincronizador y las transferencias) se amplía a las ejecuciones que escriben en un repositorio deduplicado y a la compactación; la compactación es cancelable y **cede** el destino a una ejecución que lo necesita (se reanuda después: es idempotente). Para detectar **otra instalación de Arka** escribiendo en el mismo destino (por ejemplo, el Mac antiguo tras recuperar en uno nuevo), el repositorio lleva un candado propio `locks/<install-id>.json`, renovado cada 5 min y caducado a los 30: si otro está vigente, la ejecución falla en `Preparing` con `Permanent(RepositoryInUse)` ("Otro equipo está usando este destino").

### 4. Cifrado

El cifrado sigue siendo el de cada destino (`age`, §16.1) y **las copias programadas siguen sin necesitar la contraseña**:

- Paquetes, segmentos, árboles y `key.age` se cifran con la **clave pública** del destino. `repo.json`, `RECOVERY.md` y los candados van en claro (no dicen nada del contenido).
- **Clave de deduplicación** (`DedupKey`, 32 bytes aleatorios): **una por instalación de Arka**, en el llavero (`arka/dedup/key`). De ella se derivan con HKDF-SHA256 la clave de los ids (`id_key`) y la tabla *gear*; su `key_id` (8 bytes) la identifica.
  - **Sin contraseña al copiar**: está en el llavero de este equipo, igual que las credenciales de los servidores. No permite descifrar nada (los datos van cifrados para la clave pública del destino); solo calcular ids y cortes.
  - **Viaja con las copias cifradas**: en cada destino que cifra, `.arka/dedup/key.age` la guarda cifrada con su clave pública. "Recuperar Arka" (§16.2) la vuelve a llevar al llavero al desbloquear el destino.
  - **Nunca se guarda en claro en un destino**: un destino sin cifrar no la tiene. Leer y restaurar no la necesitan (los árboles nombran los fragmentos por su id). Si se recupera Arka solo desde destinos sin cifrar, se genera una clave nueva (otra **época**): todo sigue siendo restaurable y la siguiente copia de cada tarea es completa una vez.
  - *Una por instalación y no una por destino*: con la misma clave, los ids son iguales en todos los destinos, así que una copia pendiente o una transferencia sabe qué le falta al otro destino **comparando ids**, sin volver a trocear ni a leer lo que ya tiene. Con una clave por destino habría que releer y volver a calcular cada fragmento en cada entrega.
- **Qué se ve sin la contraseña** en un destino cifrado: el número de paquetes y su tamaño (32 MiB casi todos), el tamaño de cada segmento y de cada árbol (proporcional al número de ficheros), las fechas y los nombres de servidor y tarea (como hoy, §20 pregunta 8), y cuántos bytes nuevos dejó cada copia. **No** se ven ids de fragmentos, tamaños de fragmentos, nombres ni tamaños de ficheros: están dentro de paquetes, segmentos y árboles cifrados. Y aunque se viera un id, no es el SHA-256 del contenido sino un HMAC con una clave que el destino no tiene. Rellenar los paquetes para ocultar el volumen de cambios queda fuera de esta decisión.
- **Por qué paquetes cifrados enteros** y no cada fragmento: un fichero `age` por fragmento añadiría ~200 bytes de cabecera por fragmento (un 20 % en los ficheros pequeños) y no ahorraría nada, porque copiar entre destinos con claves públicas distintas exige descifrar igualmente. Para leer un trozo de un paquete cifrado basta con descifrar su bloque STREAM de 64 KiB.
- **Qué necesita la contraseña** (o el destino desbloqueado, como hoy): restaurar, la prueba de restauración, la comprobación profunda de fragmentos, **rehacer paquetes** al compactar, reconstruir la caché del índice en otro equipo, y entregar copias pendientes o transferir **desde** un destino cifrado. Igual que con las versiones zip cifradas desde 2B-crypt.
- **Lo que no la necesita**: copiar, borrar versiones, borrar paquetes enteros que ya no usa nadie (con la caché local) y la verificación periódica de paquetes (su nombre es el SHA-256 del fichero cifrado).
- **Caché local** (`~/Library/Caches/Arka/dedup/`, `%LOCALAPPDATA%\Arka\dedup\`, `0700`): el índice de cada repositorio (ids con clave, paquetes, posiciones y recuentos de referencias; sin nombres de ficheros) y el **último árbol de cada tarea**, que sí contiene nombres y tamaños de ficheros y hace falta para detectar cambios sin contraseña. Es lo mismo que ya está en claro en este equipo durante cada copia (el staging) o en el índice de al lado de *Este Mac*; se protege con el cifrado del disco del sistema (aviso de FileVault y BitLocker, §16.2) y se borra al borrar la tarea o el destino.

### 5. Retención y compactación

- La **retención no cambia** (§7.2 y §7.4): el `RetentionEvaluator` se aplica a cada par (tarea, destino) con las mismas reglas, protegidas, `min_keep`, la más reciente correcta y "nunca tras un fallo". Borrar una versión deduplicada en un destino es borrar su **árbol** y su `.sha256` (la copia pasa a `Deleted`); los fragmentos se quedan hasta la compactación.
- **Compactación** (`Prune`): un trabajo de segundo plano por destino, con el candado del destino, cancelable, con su progreso y su resumen en la actividad. No es una fase de la ejecución, para que las copias no tarden más.
  - **Vivo** = cualquier fragmento nombrado por **cualquier árbol presente en el destino**, esté o no en el registro (un árbol desconocido de otro Arka o pendiente de `RebuildCatalog` también protege). Las copias pendientes están cubiertas porque su origen es el árbol del principal, que la retención no borra mientras haya pendientes (§7.4). Una ejecución en curso está cubierta porque tiene el candado.
  - **Orden seguro**: (1) copiar los fragmentos vivos de los paquetes a rehacer a paquetes nuevos; (2) segmento de esos paquetes; (3) **segmento consolidado** con todo lo vivo; (4) borrar los segmentos anteriores; (5) borrar los paquetes sobrantes. En cualquier corte, todo fragmento vivo sigue teniendo al menos un paquete indexado; los lectores aceptan duplicados y entradas de paquetes ya borrados.
  - **Qué se rehace**: un paquete sin nada vivo se borra (sin leerlo); uno con menos del **50 %** vivo (80 % en volúmenes, donde reescribir es barato) o de menos de 8 MiB se rehace. Como mucho **2 GiB** reescritos por compactación en destinos remotos (configurable), para acotar el tráfico y el coste.
  - **Cuándo**: después de `Retention`, si la basura estimada (desde la caché, sin I/O) supera el mayor de 5 % del físico o 256 MiB y la última compactación fue hace más de **24 h** (volúmenes) o **7 días** (remotos); inmediatamente si lo pide la cuota; y con "Compactar ahora". Con el destino cifrado y bloqueado solo borra paquetes enteros y avisa: "Desbloquea *R2 offsite* para recuperar 3,2 GB más".
  - **Coste remoto**: borrar es barato; rehacer descarga y vuelve a subir. En S3 sin tráfico de salida gratuito (Amazon S3, Wasabi tiene mínimos de retención de 90 días), el editor del destino deja subir los umbrales o desactivar el rehecho.
- **Espacio**:
  - **Físico** de un destino: suma de paquetes, segmentos y árboles. Es lo que cuentan el anillo del destino, §10.9 y la cuota.
  - **Lógico** de una versión: lo que ocuparían sus ficheros sin deduplicar.
  - **Nuevo** de una versión: lo que añadió al destino al crearla (`VersionCopy.stored_size` de una copia deduplicada).
  - **Atribuido a una tarea** en un destino: `Σ` del tamaño guardado de cada fragmento que usa alguna de sus versiones, **dividido entre el número de tareas que lo usan**, más sus árboles. La suma de lo atribuido a todas las tareas es el físico (salvo la basura, que se muestra aparte como "pendiente de compactar").
  - **Exclusivo** de un conjunto de versiones: lo que se liberaría borrándolas (fragmentos que nadie más usa). Lo calcula la caché a demanda.
- **Espacio máximo del destino** (§6.11.3): `DestinationQuotaEvaluator` recibe un modelo de espacio (`SharedSpace`, puro) en lugar de sumar `stored_size`: con `FreeOldest` simula los borrados de uno en uno con lo **exclusivo** de cada uno y, si borra, pide una compactación inmediata. Las salvaguardas no cambian. Lo liberado solo cuenta cuando la compactación lo borra de verdad; mientras tanto el destino muestra "3,2 GB pendientes de compactar".

### 6. Copias entre destinos

- **En la misma ejecución**: los paquetes nuevos de la ejecución se reparten a **todos los destinos de la tarea conectados** (cada uno los recibe cifrados para él). Una copia que ya tenía todo lo anterior recibe su segmento y su árbol en la misma ejecución. Una copia que se había quedado atrás (le faltan fragmentos de versiones anteriores) recibe los paquetes nuevos pero **no** el árbol: queda `Pending` y el sincronizador completa lo que falta. Un fallo de una copia la saca del reparto y la deja pendiente o fallida, como hoy.
- **Sincronizador** (§10.6): para una copia pendiente, lee el árbol del principal, calcula qué ids le faltan al destino (con su caché del índice), lee **solo esos** fragmentos del principal (en su sitio si es un volumen; descargando sus paquetes si no; desbloqueado si cifra, como hoy), los reempaqueta, sube paquetes y segmento, y confirma el árbol.
- **Transferencias** (§6.11.2): igual por cada versión deduplicada del alcance; el orden seguro no cambia (nada se borra del origen hasta tener el árbol confirmado en el nuevo). Al mover, liberar la copia del origen es borrar su árbol; los paquetes del origen los recoge su compactación.
- **Casos mixtos**: el modo es de la **tarea**, no del destino; cualquier destino guarda a la vez versiones zip y deduplicadas, así que no hay un "destino zip" que reciba una versión deduplicada. Las versiones zip de una tarea que pasa a incremental se quedan como zip en todos sus destinos; no se convierten. **Exportar como zip** (`ExportVersionAsZip`) materializa una versión deduplicada como un zip normal (con manifiesto e índice) en una carpeta de este equipo, para llevarla a otro sitio o abrirla sin Arka. Un destino que no admitiera el modo (los de OAuth de la fase 4, si sus API no permiten listar o borrar a este ritmo) rechaza ser destino de una tarea deduplicada al validarla (`check_targets`), con el motivo.

### 7. El resto del ciclo de vida

- **Lector de versiones** (`VersionReader`, nuevo puerto): devuelve las entradas (`ArchiveEntries`) de una versión sea cual sea su formato. Para zip, el `ZipReader` de hoy. Para deduplicada, `DedupEntries`: lee el árbol y sirve cada fichero desde sus fragmentos, con una caché de paquetes en el staging (1 GiB por defecto) y lecturas en su sitio en volúmenes.
- **Restaurar** (§10.7): `Fetching` descarga el árbol y, después, solo los paquetes que contienen fragmentos de lo seleccionado (ordenados por paquete). `Verifying` comprueba el `.sha256` del árbol y que todo lo necesario está en el índice y presente. El **contenido** se comprueba mientras se escribe: cada fragmento con su suma zstd y su HMAC (si hay clave) y cada fichero con su SHA-256 del árbol; como la escritura es temporal → *rename*, un fichero que no coincide nunca sustituye al del destino y el elemento falla con el motivo. La política de conflictos, la copia previa y la validación no cambian.
- **Prueba de restauración** (§10.11): la misma muestra de ficheros, leída de los fragmentos y comprobada contra el árbol.
- **Verificación periódica** (§10.8), por destino conectado:
  - cada árbol con su `.sha256` (como hoy el zip);
  - la lista de paquetes frente a la caché (presencia y tamaño), una vez por pasada;
  - una **muestra rotatoria** de paquetes: SHA-256 del fichero guardado frente a su nombre, hasta 2 GiB o un 5 % por pasada, de forma que en unas 20 pasadas se han releído todos (sin contraseña, también en destinos cifrados);
  - si el destino está en claro o desbloqueado, además se descomprime y se comprueba el HMAC de los fragmentos de esa muestra.
  - Un paquete dañado o ausente marca como `Corrupt` las copias cuyos árboles usan sus fragmentos (`VersionCorruptDetected`) y la caché los marca **perdidos**: la siguiente ejecución vuelve a leer los ficheros que los usaban (**autorreparación**); y "Reparar" vuelve a subir los fragmentos perdidos desde otro destino que los tenga.
- **`RebuildCatalog`** (§10.8): el escáner reconoce `*.tree.zst[.age]` junto a los `*.zip[.age]`. En claro, lee el árbol (como el índice de al lado); cifrado, su entrada de `.arka/catalog.json` o el árbol si está desbloqueado. Reconstruye además la caché del índice desde los segmentos (desbloqueado si cifra).
- **"Recuperar Arka"** (§16.2): al desbloquear un destino cifrado, también lleva `key.age` al llavero; la vista previa dice cuántas versiones son incrementales. Si solo hay destinos sin cifrar, avisa: "La próxima copia de cada tarea incremental será completa una vez".
- **Informe, búsqueda y comparación** (§12.3): sin cambios, porque el árbol es un índice de formato 3. El informe añade la sección *Deduplicación* (bytes nuevos, reutilizados, ficheros leídos y reutilizados, época de la clave). Comparar puede mezclar una versión zip y una deduplicada de la misma tarea.
- **Explorador de datos** (§14.13): sin cambios; solo abre versiones de BD, que siguen en zip (si se deduplicaran los volcados, lo haría a través de `VersionReader`).

### 8. Recuperar sin Arka

Una versión zip la abre cualquiera; una deduplicada no. Se compensa con tres cosas:

1. **Formato abierto y normativo**: [`docs/format/arka-dedup-1.md`](../format/arka-dedup-1.md), con vectores de prueba en el repositorio de código. Está pensado para poder escribir un lector en un par de cientos de líneas en cualquier lenguaje con zstd, SHA-256 y SQLite (y `age` si cifra).
2. **`arka-restore`**: una CLI pequeña e independiente (sin la app, sin Tauri, sin red), construida con el mismo crate del formato (`arka-dedup`) y publicada en cada release para macOS (universal), Windows x64 y Linux x64 (licencia GPL-3.0, como Arka). Solo lee repositorios en una carpeta de este equipo (un remoto se descarga antes, por ejemplo con `rclone` o la CLI de su proveedor):
   - `arka-restore list <repo>`: tareas y versiones (incremental o zip);
   - `arka-restore ls <repo> <versión> [ruta]`;
   - `arka-restore restore <repo> <versión> <carpeta> [--include <glob>]…`;
   - `arka-restore export-zip <repo> <versión> <fichero.zip>`;
   - `arka-restore check <repo> [--read-data] [--rebuild-index]`.
   
   En un destino cifrado pide la contraseña (o las 24 palabras) y abre `.arka/keys/identity.age` él mismo, o acepta `--identity <fichero>` con la identidad ya descifrada con `age -d`. Para las versiones zip solo lista e indica que se abren con cualquier programa (descifrándolas antes con `age` si hace falta).
3. **Lo que se queda en cada destino**: `.arka/dedup/RECOVERY.md` (en claro, en español y en inglés: qué es la carpeta, dónde descargar `arka-restore` en el repositorio público de Arka y los comandos de arriba) y, en los destinos de volumen, una copia de `arka-restore` para cada sistema en `.arka/dedup/tools/` (~5 MB cada una; desactivable). La hoja de recuperación del cifrado (§16.1) añade un párrafo con los mismos pasos, y el README del proyecto una sección "Recuperar copias incrementales sin Arka".

### 9. Ejecución (pipeline)

Mismas fases (§10.2), con este contenido en una tarea deduplicada:

| Fase | Incremental deduplicada |
|---|---|
| `Preparing` | Abre el repositorio del principal (lo **inicializa** la primera vez: `repo.json` y, si cifra, `key.age`), toma los candados, comprueba la clave del llavero, pone al día la caché del índice (segmentos nuevos), carga el **árbol anterior** de la tarea (el de la última versión disponible en el principal) y estima los bytes nuevos (ficheros que parecen cambiados × 1,0) para la comprobación de espacio |
| `Extracting` ("Leyendo cambios") | Lista el origen y decide, fichero a fichero, si **reutilizar** la fila del árbol anterior sin leerlo o **leerlo**. Lo leído se trocea en `spawn_blocking` (canal acotado, como el escritor de zip) mientras se calcula su SHA-256 |
| `Compressing` ("Empaquetando") | A la vez que `Extracting`: cada fragmento que no está en el índice ni en esta ejecución se comprime y entra en el paquete abierto del staging; al llenarse, se cierra, se verifica y pasa a la cola de subida |
| `Verifying` | Cada paquete antes de subirlo (tabla, zstd y HMAC). Al final, el árbol: todos sus fragmentos están en el índice o en paquetes de esta ejecución, y las sumas de tamaños cuadran |
| `Storing` | Los paquetes se suben **en cuanto se cierran** (solapado con la lectura; cola de 4 paquetes por destino, ≤ 128 MiB de staging), a todos los destinos conectados. Al final: último paquete, segmento, comprobación de presencia y árbol (confirmación) en cada destino |
| `Cataloging` | `BackupVersion` con `format = Dedup` y sus estadísticas |
| `Retention` | Igual; programa la compactación si toca |
| `Cleanup` | Borra los paquetes y el árbol del staging, aborta las subidas en curso y borra (lo que pueda) los paquetes que esta ejecución subió si no llegó a escribir su segmento |

- **Detección de cambios** (`ChangeDetector`, servicio de dominio puro): se reutiliza la fila anterior si existe, estaba guardada (`stored`), es de la misma época de clave, ninguno de sus fragmentos está marcado como perdido, y coinciden el tamaño y la fecha de modificación a la precisión del origen (nanosegundos en local; segundos en SFTP y en FTP con `MLSD`). En local además el `inode`, el dispositivo y el `ctime`. Se **lee siempre** si la fecha es posterior al inicio del listado menos 2 s (fichero que se está escribiendo, como el "racy git"), si el origen es FTP sin `MLSD` (fechas de minuto o de día), en la **primera copia** tras cambiar de clave, y en la **lectura completa periódica** (cada 30 días por defecto, `BackupOptions.full_read_every`; "Leer todo en la próxima copia" en el panel). Un fichero leído cuyo SHA-256 resulta igual al anterior cuenta como "sin cambios de contenido".
- **Ventaja principal por SFTP y FTP**: un fichero sin cambios **no se descarga**.
- **Cancelación**: entre ficheros, entre fragmentos y entre subidas de paquetes. Lo subido sin segmento lo borra `Cleanup` o, si no puede, la compactación tras 24 h.
- **Telemetría** (`run://progress`): además de lo de hoy, `bytesRead` (leído del origen), `bytesNew` y `bytesReused` (sin comprimir), `bytesUploaded` (guardado, ya comprimido y cifrado), `filesRead`, `filesReused` y `chunksNew`. La ETA se calcula con los bytes de los ficheros a leer (conocidos tras la detección) y la subida de lo nuevo, con el límite de ancho de banda si lo hay.

### 10. Límite de ancho de banda

- **Política** (`BandwidthPolicy`, value object puro): límite de **subida** y de **bajada** (64 KiB/s como mínimo; `None` sin límite) y una **franja horaria** opcional: reglas `{ días, desde, hasta, subida?, bajada? }` en la hora local ("de lunes a viernes de 9 a 18 h, 2 MB/s"); fuera de las reglas, los límites base. `policy.limits_at(hora local)` decide.
- **Ámbitos** (todos se aplican a la vez; manda el más restrictivo):
  - **general** (Ajustes → *Red*): todo el tráfico de red de Arka;
  - **por destino**: lecturas y escrituras de ese destino;
  - **por servidor**: extracción (bajada) y restauraciones y subidas del explorador (subida).
  
  Por defecto no hay límites. *Este Mac* y los discos locales no se limitan (un NAS montado sí: es red); el ámbito general solo cuenta destinos remotos, NAS y servidores que no son *Este Mac*.
- **Cubo de fichas** (*token bucket*): uno por ámbito y sentido, con capacidad de 1 s de su límite (256 KiB como mínimo) y recarga continua. Un trozo de 64 KiB pide fichas a **todos** sus cubos. La franja se revisa cada minuto y cambia los límites en caliente.
- **Dónde se engancha**: `TransferContext` gana `throttle: Option<Arc<dyn Throttle>>` (`acquire(bytes)`), que la aplicación obtiene del puerto `BandwidthGovernor` según los ámbitos de cada operación. Lo llaman, por cada trozo, los adaptadores de `DestinationStore` y `RepositoryObjects` (escritura y lectura), `FileSource::open`, `FileWriter::write_atomic`, `RemoteFs` (explorador) y el escritor de salida de `DatabaseDumper`.
  - Limitar un volcado de BD alarga su transacción consistente; por eso el límite de un servidor **no** se aplica a los volcados salvo que se marque "Aplicar también a las bases de datos".
- **Progreso y velocidad**: las muestras de progreso llevan `limitBps` cuando un límite frena la operación; la ETA usa el menor entre la velocidad medida y el límite. Las muestras de velocidad de un destino tomadas con límite se marcan (`throttled`) y **no** cuentan para su nivel de velocidad ni para su degradación (§6.11.1).

### 11. Interfaz

Calma por defecto (§14.1): nada nuevo se mueve si no comunica algo.

- **Asistente de tareas**, paso *Opciones* (ficheros): "Modo de copia" con dos tarjetas: *Copia completa (zip)* ("Cada copia es un zip independiente que se abre con cualquier programa") e *Incremental deduplicada* ("Solo se lee del servidor y se guarda lo que ha cambiado; cada versión sigue siendo completa al restaurar. Para abrirla sin Arka hace falta la herramienta `arka-restore`"), con la estimación del ahorro cuando hay datos. Lectura completa periódica en *Avanzado*.
- **Registro**: insignia "incremental · 120 MB nuevos de 4,2 GB" en cada versión deduplicada; el informe, sección *Deduplicación*; "Exportar como zip…".
- **Espacio**: en el panel de un destino y en Destinos, **físico** frente a **lógico** ("Ocupa 310 GB · guarda 4,1 TB de versiones · ahorro ×13") y "pendiente de compactar"; por tarea, lo atribuido y lo exclusivo. "Compactar ahora" en el panel del destino.
- **Esquema**: las partículas servidor → Mac son lo **leído** del servidor y las de Mac → destino lo **subido**: una copia incremental sin cambios apenas mueve partículas, que es exactamente lo que pasa. La etiqueta de la línea en *Copiando* dice "12 % · 4 MB/s · 98 % sin cambios". La compactación usa el estado *Copiando* de la línea Mac → destino sin partículas hacia el Mac (solo sube lo rehecho) y su progreso en el dock. Sin estados de línea nuevos.
- **Ancho de banda**: Ajustes → *Red* (límite general y franjas, con una vista de la semana como la del calendario), el editor del destino y el del servidor ("Límite de velocidad"); el *tooltip* de una línea limitada dice "limitada a 2 MB/s (horario de oficina)" y el dock lo marca con un icono `gauge`.

### 12. Migración y compatibilidad

- **Versiones existentes**: los zip siguen siendo válidos y restaurables; nada se convierte.
- **Cambiar el modo**: solo las versiones siguientes. Pasar de incremental a zip deja los árboles y paquetes hasta que la retención borra sus versiones y la compactación los recoge.
- **Bajar de versión de Arka**: no se admite después de la migración de las copias incrementales (como con cualquier migración). Una versión anterior que abriera un destino ignora `.arka/dedup/` y los `*.tree.zst` (su `remove_orphans` solo borra `.sha256` sin su fichero, y los árboles lo tienen) y sigue leyendo los zip.
- **Migraciones** (con el número que toque al implementarlas):
  - copias incrementales: `versions.format` (`'zip'` por defecto), `versions.logical_bytes`, `versions.new_bytes`; `version_copies.new_bytes`; `rm_versions` con los mismos; tabla `dedup_repositories(destination_id PK, repo_id, encrypted, key_ids_json, created_at, physical_bytes, logical_bytes, garbage_bytes, packs, last_prune_at, last_prune_json, last_pack_check_at, version)` y su read model en `rm_destinations` (`physical_bytes`, `logical_bytes`, `garbage_bytes`).
  - ancho de banda: `destinations.bandwidth_json` y `servers.bandwidth_json` (el general va en `settings`, clave `bandwidth`).
  - `BackupOptions.format` y `full_read_every` van en `options_json` (sin migración: las tareas guardadas sin ellos son `Zip`).
- **Dominio**: `VersionFormat`, `ChunkId`, `PackId`, `KeyId` de deduplicación (`DedupKeyId`), `DedupStats`, `BandwidthPolicy`, `RateLimit`, `BandwidthWindow`; servicios puros `ChangeDetector`, `PrunePlanner`, `SharedSpace` y la ampliación de `DestinationQuotaEvaluator`. Eventos: `PlanFormatChanged` (*Tasks*, auditoría), `DedupRepositoryInitialized`, `DedupRepositoryPruned`, `DedupRepositoryDamaged`, `DestinationBandwidthChanged` (*Storage*), `ServerBandwidthChanged` (*Inventory*). `VersionRecorded` lleva el formato y las estadísticas.
- **Puertos** (§11.1): `RepositoryObjects` (objetos de `.arka/dedup/` en un destino), `DedupRepositories` (abrir, escribir, leer, compactar y comprobar un repositorio), `DedupKeys` (llavero y `key.age`), `DedupCache`, `VersionReader` y `BandwidthGovernor`.
- **Crates nuevos del workspace**: `crates/dedup` (`arka-dedup`: formato, troceado, paquetes, índice, árbol y caché; síncrono y sin red, como `engines`) y `crates/restore-cli` (binario `arka-restore`). Regla de dependencias: `infrastructure → dedup` y `restore-cli → dedup`; `dedup` no depende del dominio. AGENTS.md §2 y §4.1 y `app/tests/architecture.rs` lo comprueban.
- **Dependencias externas: ninguna crate nueva** en `Cargo.lock`:
  - `zstd` 0.14 (ya está por `zip`), `hmac` 0.13 y `hkdf` 0.13 (ya están por `russh` y `elliptic-curve`, y son las que casan con `sha2` 0.11), `sha2`, `age`, `rusqlite`: pasan a ser dependencias directas de `arka-dedup`.
  - **FastCDC propio** (~200 líneas con pruebas) en vez del crate `fastcdc`: ese crate fija su tabla *gear* y no deja derivarla de una clave (punto 4).
  - **Cubo de fichas propio** (~100 líneas) en vez de `governor`: solo hace falta un cubo asíncrono con límites que cambian en caliente.
  - La CLI analiza sus argumentos a mano (`std::env::args`), sin `clap`, para seguir pequeña.

## Decisiones confirmadas (2026-11-29)

1. **Modo por defecto**: la copia completa (zip) sigue siendo el modo por defecto; el asistente recomienda el incremental en las tareas de ficheros grandes, pero no lo activa solo.
2. **Caché local del último árbol**: sí, en la carpeta de caché de este equipo, para saber qué ha cambiado sin leer nada del destino (punto 7).
3. **`arka-restore` en el destino**: se copia en los destinos de volumen (disco, pendrive, NAS); en los remotos, solo en las releases.
4. **Compactación en S3 con salida de pago**: sí, con un tope de 2 GiB reescritos por pasada (configurable).
5. **Volcados de BD**: siguen en zip; la deduplicación de volcados queda para después de medir con volcados reales.

## Alternativas descartadas

| Alternativa | Por qué no |
|---|---|
| Usar `restic` o `borg` como binario externo | Lo mismo que en ADR-011: errores como texto, sin llavero, sin progreso propio ni pruebas de contrato, y otro formato de destino con otro cifrado (los destinos dejarían de abrirse con `age`). |
| Incrementales por fichero (copiar solo los ficheros cambiados a un zip "diferencial") | Restaurar exige encadenar zips y la retención no puede borrar uno sin romper los siguientes; un fichero grande que cambia un byte se copia entero. |
| Bloques de tamaño fijo | Un desplazamiento invalida todos los bloques siguientes (punto 2). |
| BLAKE3 | Más rápido en x86, pero dependencia nueva y un segundo *hash* en un sistema donde todo es SHA-256, sin ser el cuello de botella (punto 2). |
| Un objeto por fragmento en el destino | Millones de objetos: listas lentas en S3 y FTP, coste por petición y sistemas de ficheros (FAT32, exFAT) que sufren con tantos ficheros. |
| Clave de deduplicación por destino | Cada copia pendiente o transferencia obligaría a releer y volver a calcular todos los fragmentos (punto 4). |
| Ids sin clave (SHA-256 del fragmento) | Quien tuviera un destino podría confirmar si contiene un fichero conocido; y la tabla *gear* fija hace predecibles los cortes. |
| Árboles por carpeta (Merkle) | Más compactos con millones de ficheros, pero obligan a rehacer informe, búsqueda, comparación y selección de la restauración (punto 2). Posible formato 2. |
| Compactar dentro de cada ejecución | Alarga todas las copias y, en remoto, cuesta tráfico en cada una. |

## Consecuencias

- **Espacio y red**: una tarea de ficheros grande que cambia poco pasa de guardar y transferir el origen entero en cada copia a solo lo nuevo; por SFTP y FTP tampoco se descarga lo que no cambió.
- **Dos formatos de versión** conviven para siempre (zip y deduplicada); el código que lee versiones pasa por `VersionReader`.
- **Sin Arka** ya no basta con descomprimir: se mitiga con el formato abierto, `arka-restore` en cada release y en los volúmenes, y "Exportar como zip".
- **Caché local** nueva en este equipo (índices y último árbol de cada tarea), reconstruible desde los destinos.
- **Compactación**: un trabajo nuevo de segundo plano, con su coste en destinos remotos acotado y configurable.
- **Ancho de banda**: todo el tráfico de red de Arka se puede limitar por destino, por servidor y en general, con franjas horarias.
- **UI**: opción en el asistente, insignias y espacio físico/lógico; ningún estado de línea nuevo.
- **Pruebas**: contrato de `RepositoryObjects` en los cinco tipos de destino, propiedades del troceado y de la compactación, inyección de cortes y vectores del formato.
