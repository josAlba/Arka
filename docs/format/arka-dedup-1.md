# Formato de repositorio deduplicado de Arka · versión 1

> Especificación abierta del formato que usan las tareas de ficheros en modo **incremental deduplicada** ([ADR-013](../adr/0013-copias-incrementales-deduplicadas.md), SDD §12.4).
> Está escrita para que cualquiera pueda leer un repositorio **sin Arka**: con la herramienta `arka-restore` o con un programa propio.
> Este documento es normativo: si el código y este texto no coinciden, es un error del código. Cualquier cambio incompatible exige `format_version = 2` y un documento nuevo.

Convenciones:

- Todos los enteros son **little-endian** y sin signo, salvo que se diga otra cosa.
- `hex(x)` es hexadecimal en **minúsculas**.
- "Cifrado" significa un fichero [`age`](https://age-encryption.org/v1) (cabecera X25519 y cuerpo STREAM) dirigido a las claves públicas del destino (`.arka/keys/recipients.txt`, SDD §16.1).
- Las fechas son segundos Unix (UTC) en los ficheros binarios y RFC 3339 en los JSON.

## 1. Estructura

El repositorio deduplicado vive en la **misma raíz** que las versiones zip de las demás tareas del destino (SDD §12.1):

```
<raíz del destino>/
├── .arka-repository.json                       (ya existía: id del destino y formato)
├── .arka/keys/…                                (ya existía, solo si el destino cifra: §16.1)
├── .arka/dedup/
│   ├── repo.json                               en claro, se escribe una sola vez
│   ├── key.age                                 solo si el destino cifra: claves de deduplicación
│   ├── key.age.mac                             su MAC (§3.1; las escrituras anteriores a la 0.3.2 no lo tienen)
│   ├── RECOVERY.md                             cómo recuperar sin Arka (en claro)
│   ├── locks/<install-id>.json                 candado de escritura (en claro)
│   ├── packs/<aa>/<pack-id>.pack[.age]         paquetes de fragmentos
│   ├── index/<segment-id>.idx[.age]            segmentos del índice
│   └── tools/arka-restore-<so>-<arq>[.exe]     opcional: la herramienta de recuperación
│                                               (arka-restore-macos-universal,
│                                                arka-restore-windows-x86_64.exe,
│                                                arka-restore-linux-x86_64)
└── <servidor>/<tarea>/
    ├── 2026-11-26_031500.tree.zst[.age]        árbol de la versión (la versión en sí)
    └── 2026-11-26_031500.tree.zst[.age].sha256
```

- `<aa>` son los **2 primeros caracteres** de `<pack-id>` (256 carpetas como mucho).
- Un destino que **no** cifra no tiene ningún fichero `.age` en `.arka/dedup/` ni en los árboles; uno que cifra los tiene **todos** cifrados salvo `repo.json`, `RECOVERY.md`, `locks/` y `tools/`.
- Los nombres de las carpetas `<servidor>/<tarea>/` y de los árboles son los mismos que los de las versiones zip (§12.1, `VersionNamer`).

## 2. `repo.json`

```json
{
  "format": "arka-dedup",
  "format_version": 1,
  "repo_id": "01937a2e-5c1f-7c3e-9a10-2b6f0d8e4c11",
  "created_at": "2026-12-01T03:15:00Z",
  "encrypted": true,
  "chunker": { "algorithm": "fastcdc2020-keyed", "min": 524288, "avg": 1048576, "max": 8388608 },
  "chunk_id": "hmac-sha256",
  "pack_id": "sha256",
  "compression": "zstd",
  "pack_target": 33554432,
  "pack_max": 67108864
}
```

- `repo_id`: UUID v7 propio del repositorio deduplicado (no es el id del destino). Sus 16 bytes van en cada paquete y cada segmento.
- Un lector **debe** rechazar `format_version` mayor que la que conoce y cualquier `algorithm`, `chunk_id`, `pack_id` o `compression` desconocido.

## 3. Claves de deduplicación

Cada instalación de Arka tiene una **clave de deduplicación** `K` (32 bytes aleatorios). De ella se derivan, con HKDF-SHA256 (RFC 5869):

```
salt = "arka-dedup/1"                                   (12 bytes ASCII)
id_key  = HKDF-Expand(HKDF-Extract(salt, K), "chunk-id",    32)
gear    = HKDF-Expand(HKDF-Extract(salt, K), "fastcdc-gear", 2048)   → 256 u64 little-endian: G[0..256]
key_id  = SHA-256("arka-dedup/1 key-id" ‖ K)[0..8]       (8 bytes; se muestra como hex de 16 caracteres)
```

- Una clave nueva (otra instalación, o la anterior perdida) es una **época** distinta: sus fragmentos tienen otros ids y no se deduplican con los de otras épocas. Un repositorio puede contener varias épocas; cada paquete dice la suya (`key_id`).
- **Leer y restaurar no necesita `K`**: los árboles nombran los fragmentos por su id y el índice dice dónde están. `K` solo hace falta para **escribir** versiones nuevas deduplicadas y para la comprobación profunda de un fragmento (§8).
- **`key.age`** (solo en destinos que cifran): JSON cifrado con las claves públicas del destino:

```json
{ "keys": [ { "key_id": "3f9a1c0b7e2d4a65", "key": "<base64 de K>", "created_at": "2026-12-01T03:15:00Z" } ] }
```

  Contiene todas las épocas que el repositorio ha usado, la más nueva primero. Un destino que no cifra **no** guarda `K` en ningún sitio.

### 3.1 MAC de los ficheros sellados con la clave pública

`key.age` y las instantáneas de configuración (`.arka/config/arka-config.xml.age` y `.arka/config/config-password.age`, SDD §16.2) se cifran con la clave **pública** del destino, que está en claro a su lado: cualquiera que pueda escribir en el destino podría sustituirlos por ficheros suyos (con claves de deduplicación o una configuración que él conozca). Por eso cada uno lleva al lado `<fichero>.mac`, que solo puede calcular quien tiene la **identidad**:

```
clave_mac = HMAC-SHA256(clave = "AGE-SECRET-KEY-1…" (una línea de la identidad), "arka meta-mac v1")
<fichero>.mac = hex(HMAC-SHA256(clave_mac, "arka-meta-mac-v1" ‖ 0x00 ‖ nombre ‖ 0x00 ‖ contenido))
```

- `nombre` es la ruta dentro de `.arka/` (`dedup/key.age`, `config/arka-config.xml.age`, `config/config-password.age`), para que no se puedan intercambiar.
- `contenido`: el **texto en claro** de `key.age` (el JSON de arriba) y los **bytes cifrados** tal como están en el destino de las instantáneas.
- Al leer, vale cualquier clave de la identidad (tras una rotación, los ficheros anteriores se escribieron con la anterior). Un MAC que no coincide: el fichero se rechaza. Uno que falta: el fichero lo escribió un Arka anterior; se acepta y se avisa.
- Arka escribe sin la contraseña (las copias programadas): guarda en el llavero la `clave_mac` de la clave más nueva cada vez que tiene la identidad abierta (al activar el cifrado, desbloquear, cambiar la contraseña o rotar la clave). Una instalación que nunca la ha tenido escribe sin `.mac` (y borra uno anterior).

## 4. Troceado (FastCDC con tabla *gear* propia)

Un fichero se corta en **fragmentos** con FastCDC (Xia et al., 2020) con normalización de nivel 2 y una tabla *gear* derivada de la clave (§3). Parámetros fijos del formato 1:

| | Bytes |
|---|---|
| `MIN` | 524 288 (512 KiB) |
| `AVG` | 1 048 576 (1 MiB) |
| `MAX` | 8 388 608 (8 MiB) |
| `MASK_S` | 22 bits a uno en las posiciones altas: `0xFFFF_FC00_0000_0000` |
| `MASK_L` | 18 bits a uno en las posiciones altas: `0xFFFF_C000_0000_0000` |

Corte de `data` (lo que queda del fichero desde el inicio del fragmento actual):

```
fn cut(data) -> usize:
    n = len(data)
    if n <= MIN: return n
    if n > MAX: n = MAX
    normal = min(AVG, n)
    fp: u64 = 0
    i = MIN
    while i < normal:
        fp = (fp << 1) wrapping_add G[data[i]]
        if fp & MASK_S == 0: return i + 1
        i += 1
    while i < n:
        fp = (fp << 1) wrapping_add G[data[i]]
        if fp & MASK_L == 0: return i + 1
        i += 1
    return n
```

- El resultado depende **solo** de los bytes del fichero y de `G`; nunca del tamaño de las lecturas. Un fichero vacío no tiene fragmentos. Un fichero de hasta `MIN` bytes es un único fragmento.
- Id del fragmento: `chunk_id = HMAC-SHA256(id_key, bytes del fragmento sin comprimir)` (32 bytes).

## 5. Paquetes (`.pack`)

Un paquete agrupa fragmentos (normalmente hasta 32 MiB; nunca más de 64 MiB) para que un destino remoto no reciba millones de objetos.

```
Cabecera (36 bytes)
  magic        "ARKAPACK"        8
  version      u8 = 1            1
  reserved     [0; 3]            3
  key_id       [u8; 8]           8   época de la clave de sus fragmentos
  repo_id      [u8; 16]         16
Blobs                                 uno tras otro, sin relleno
Tabla final
  entradas     count × 48 bytes:
      id          [u8; 32]
      kind        u8   (1 = datos de fichero; el resto, reservado)
      flags       u8   (bit 0 = el blob es un *frame* zstd; si no, son los bytes tal cual)
      reserved    u16 = 0
      offset      u32  desde el inicio del fichero (descifrado)
      stored_len  u32  bytes del blob en el paquete
      raw_len     u32  bytes del fragmento sin comprimir
  count        u32
  table_len    u32  = count × 48 + 16
  magic        "ARKAEND1"        8
```

- **Blob**: un *frame* zstd con el tamaño de contenido y la suma de comprobación del *frame* (xxHash64) activados, o los bytes sin comprimir si comprimir no ahorra al menos un 3 %.
- **Id del paquete**: `pack_id = SHA-256 del fichero tal como está guardado` (después de cifrar, si el destino cifra). El nombre es `hex(pack_id)` con `.pack` o `.pack.age`. Así **cualquiera puede comprobar un paquete sin clave ni contraseña**: su SHA-256 tiene que ser su nombre.
- Un mismo id de fragmento puede aparecer en más de un paquete (tras una compactación interrumpida); cualquiera de sus copias vale. Dentro de un mismo paquete, un escritor no repite ids.
- **Un lector debe rechazar** el paquete (no confiar en él) si: la cabecera no empieza por `ARKAPACK`, `version ≠ 1` o los bytes reservados no son cero; el final no es `ARKAEND1`, `table_len ≠ count × 48 + 16` o la tabla no cabe detrás de la cabecera; una entrada tiene `kind ≠ 1`, bits de `flags` distintos del 0, `reserved ≠ 0`, `raw_len` fuera de `1..=MAX`, `stored_len = 0`, o es un blob sin comprimir con `stored_len ≠ raw_len`; o los blobs no van **exactamente** uno tras otro desde el byte 36 hasta el inicio de la tabla (en el orden de la tabla, sin huecos ni solapes). Un paquete vacío (`count = 0`, 52 bytes) es válido.
- Un *frame* zstd de un blob tiene que ser **un único** *frame* con su suma de comprobación y con un tamaño de contenido igual a `raw_len`.
- Para leer un paquete cifrado se descifra con `age`. Para leer solo un trozo, el cuerpo STREAM de `age` va en bloques de 64 KiB de texto (65 552 bytes cifrados con la etiqueta), así que se puede descifrar solo el bloque que contiene `offset`.

## 6. Segmentos del índice (`.idx`)

Dicen en qué paquete está cada fragmento sin tener que abrir los paquetes.

```
Cabecera
  magic        "ARKAIDX1"        8
  repo_id      [u8; 16]         16
  kind         u8   (0 = de una escritura, 1 = consolidado por una compactación)
  reserved     [0; 7]            7
  created_at   i64               8
  packs        u32               4
Por cada paquete
  pack_id      [u8; 32]
  stored_size  u64                    tamaño del fichero del paquete
  key_id       [u8; 8]
  entries      u32
  entradas     entries × 48 bytes    igual que la tabla final del paquete
Final
  magic        "ARKAIEND"        8
  sha256       [u8; 32]              SHA-256 de todo lo anterior, `ARKAIEND` incluido (texto, sin cifrar)
```

- Nombre: `<AAAAMMDDThhmmssZ>-<uuid v7>.idx` (`.idx.age` si el destino cifra), con el UUID en minúsculas y con guiones: `20251201T031500Z-01937a2e-5c1f-7c3e-9a10-2b6f0d8e4c11.idx`.
- Las entradas de cada paquete cumplen las mismas reglas que su tabla (§5), incluida la de ir una tras otra desde el byte 36; su último blob termina antes de `stored_size`. Un lector rechaza el segmento entero si la suma no cuadra, si sobran o faltan bytes o si `kind` no es 0 ni 1.
- **El índice del repositorio es la unión de todos los segmentos.** Una entrada cuyo paquete ya no existe se ignora (otra copia del mismo fragmento puede estar en otro paquete).
- Si se pierden los segmentos, el índice se reconstruye leyendo la tabla final de cada paquete (`arka-restore check --rebuild-index`).

## 7. Árbol de la versión (`.tree.zst`)

El árbol **es** la versión: una base SQLite (el índice de la versión del SDD §12.3, `PRAGMA user_version = 3`, `PRAGMA application_id = 0x41524B41`) comprimida entera con zstd (un *frame*, nivel 9) y, si el destino cifra, cifrada después.

- Tablas: las de §12.3 (`backup`, `host`, `server`, `plan_snapshot`, `phases`, `files`, `db_tables`, `db_objects`, `warnings`, `log`, `ignore_files`) más:
  - `files.chunks BLOB`: los ids de sus fragmentos concatenados, en orden (`n × 32` bytes; vacío en un fichero vacío; `NULL` en carpetas, enlaces y ficheros no guardados);
  - `files.inode INTEGER`, `files.dev INTEGER`: solo en orígenes locales (detección de cambios);
  - `files.reused INTEGER`: 1 si se tomó del árbol anterior sin leerlo;
  - `files.mtime_nsec INTEGER`, `files.ctime_nsec INTEGER`: nanosegundos de `mtime` y `ctime` en orígenes locales (la detección de cambios de las copias incrementales distingue un fichero reescrito dentro del mismo segundo). Un árbol escrito por una versión anterior no tiene las columnas: se leen como `NULL` y sus fechas siguen comparándose al segundo;
  - tabla `dedup(repo_id TEXT, key_id TEXT, parent_version TEXT, chunker TEXT, chunks_total INTEGER, chunks_new INTEGER, logical_bytes INTEGER, new_raw_bytes INTEGER, new_stored_bytes INTEGER, files_read INTEGER, files_reused INTEGER)`, con una sola fila: `repo_id` es el UUID con guiones de `repo.json`, `key_id` el `hex` de la clave (16 caracteres) y `chunker` el texto `fastcdc2020-keyed/524288/1048576/8388608`;
  - columna `backup.format` (`'dedup'`).

  El esquema completo (con los tipos de cada columna) es `arka_dedup::tree::SCHEMA`; las tablas y columnas del índice de §12.3 están en el mismo orden y con los mismos tipos, y las de este formato van al final de cada tabla.
- `files.zip_entry`, `files.crc32` y `files.stored_size` son `NULL`. `files.sha256` es el SHA-256 del fichero entero, como en §12.3.
- El `.sha256` de al lado es el SHA-256 del fichero tal como está guardado (`.tree.zst` o `.tree.zst.age`).
- Un árbol presente en el destino es una versión **confirmada**: todo lo que nombra tiene que existir en algún paquete indexado (§9).

## 8. Restaurar y comprobar

Restaurar un fichero `f` del árbol:

1. Para cada id de `f.chunks`, buscarlo en el índice (§6) → paquete, `offset`, `stored_len`, `flags`.
2. Leer el blob, descomprimirlo si `flags & 1` (zstd comprueba su suma de *frame*), y comprobar que mide `raw_len`.
3. Si se tiene `K` (o `key.age` y la contraseña): comprobar `HMAC-SHA256(id_key, bytes) == id`.
4. Escribir los bytes en orden. Al terminar, el SHA-256 del fichero tiene que ser `f.sha256`; si no, el fichero restaurado no vale.
5. Fechas y permisos: `mtime` y `mode` de la fila.

Comprobar el repositorio sin contraseña ni clave: el SHA-256 de cada paquete es su nombre; cada árbol coincide con su `.sha256`; con la contraseña, además, cada entrada de cada árbol existe en el índice.

## 9. Escritura y consistencia (para quien escriba el formato)

- **Orden de una escritura**: paquetes nuevos → segmento del índice que los describe → `.sha256` del árbol → árbol. El árbol es el **punto de confirmación**. Cada objeto se escribe de forma atómica (nombre temporal y *rename*, o el mecanismo equivalente del destino: SDD §12.4).
- **Un solo escritor** por repositorio: el candado `locks/<install-id>.json` (`{ "install_id", "host", "kind": "write" | "prune", "acquired_at", "refreshed_at" }`, renovado cada 5 min; caduca a los 30 min).
- **Compactación** (borrar lo que ya no usa ningún árbol): (1) copiar los fragmentos vivos de los paquetes a rehacer a paquetes nuevos; (2) escribir su segmento; (3) escribir un segmento consolidado con todo lo vivo; (4) borrar los segmentos anteriores; (5) borrar los paquetes sobrantes. Un fragmento nombrado por un árbol presente **nunca** se queda sin un paquete indexado, se corte donde se corte.
- Un paquete que ningún segmento nombra es un resto de una escritura cortada: se puede borrar si tiene más de 24 h.

## 10. Vectores de prueba

El repositorio de código incluye `crates/dedup/tests/vectors/`. Toda implementación de este formato (incluida `arka-restore`) debe reproducirlos; los ficheros están congelados y no se editan. La prueba `crates/dedup/tests/vectors.rs` los comprueba en cada `cargo test`.

**Clave y entradas**:

- `K` = los 32 bytes `00 01 02 … 1f`.
- `repo_id` = `01937a2e-5c1f-7c3e-9a10-2b6f0d8e4c11`.
- **Entrada A**: 5 255 225 bytes de SplitMix64 con semilla `0x0123456789abcdef`: en cada paso `s = s + 0x9e3779b97f4a7c15`, `z = s`, `z = (z ^ (z >> 30)) × 0xbf58476d1ce4e5b9`, `z = (z ^ (z >> 27)) × 0x94d049bb133111eb`, `z = z ^ (z >> 31)` (aritmética módulo 2⁶⁴); cada `z` se escribe en *little-endian* y el flujo se corta en la longitud pedida.
- **Entrada B**: 16 777 316 bytes a cero (dos cortes forzados en `MAX`).

**Claves derivadas** (§3):

| | Valor |
|---|---|
| `id_key` | `585c92c162777f20e70e97b384b740a275b7a19a480bf80ddd2409278cdd9120` |
| `key_id` | `32536346461b1e24` |
| SHA-256 de los 2048 bytes de `gear` | `db28c49a5b4cdc725bece5b9867e7e15d2e2e09525c4060e5d04b2b71915eac5` |
| `G[0]` · `G[255]` | `6f4e5bda4090aacb` · `2493837e8614c5c4` |

**Troceado** (§4; posición, longitud e id de cada fragmento):

| Entrada | Posición | Longitud | `chunk_id` |
|---|---:|---:|---|
| A | 0 | 813 728 | `ce566e1f75805cb81840c9887caf81e0f90710847068c403ce646944c1c15cfe` |
| A | 813 728 | 963 094 | `e5f3bc20caf660cedcc6e7ea44093c841466d814867e75cd8c829c25caac4a4c` |
| A | 1 776 822 | 1 106 334 | `82451f674b769eaacabf34f401927c816a5ed782e7b38530e865b1e3b33011ad` |
| A | 2 883 156 | 1 395 220 | `5a9434d56e0b90a6a390b593c393b9a1f7d711dab98214007fa14f7ba51ea830` |
| A | 4 278 376 | 976 849 | `64f3e50e4d4d88151490bea50282a25ca00a264269fd5eb9ef2b3543b5d216fa` |
| B | 0 | 8 388 608 | `a0d8b83e52da296b5bcebd2f4285689d78f6a967bd71cbaa6ce26ebbca95b460` |
| B | 8 388 608 | 8 388 608 | `a0d8b83e52da296b5bcebd2f4285689d78f6a967bd71cbaa6ce26ebbca95b460` |
| B | 16 777 216 | 100 | `c79ace1e53291b13b474435c730c039acbcaab5f84a94069a5c9a0f2f58503ef` |

Los SHA-256 de las entradas son `504f580a400c3f5a80caf6d6619bc64112924d1346569ba2e5ec27e812054b70` (A) y `1d8ac2fe04dccff30b99758721c84eb12c6d5b383a46b81f722be8fcf7ad5725` (B). Estos valores se calcularon con una implementación independiente escrita solo a partir de este documento, y coinciden con los de Arka (`chunking.txt`).

**Paquete, segmento y árbol**:

| Fichero | Bytes | SHA-256 | Qué contiene |
|---|---:|---|---|
| `pack-1.pack` | 3 175 | `9cac8df62f1eb7f9abdb3d6b4ac9a457bc1e532424d4c8b1275927256d31437b` | Cabecera con `key_id` y `repo_id` de arriba y dos fragmentos: `"Arka "` repetido 2000 veces (10 000 bytes, blob zstd de 27 bytes en la posición 36; id `07de6de2…52664372`) y 3000 bytes de SplitMix64 con semilla `0xfeedfacecafebeef` (sin comprimir, en la posición 63; id `83bfd409…cd121121`) |
| `segment-1.idx` | 232 | `b8572596e988c3fd0b25f54a83d9b75e5255bfa99be5b18b8656677583213705` | Un segmento de escritura (`kind = 0`, `created_at = 1764558900`) que describe `pack-1.pack` (su `pack_id` es el SHA-256 de arriba) |
| `tree-1.tree.zst` | 1 597 | `710e77d16d31b68fcc9fcdec25cfdcb494f6b253cde261e83ef327b669a3c7a0` | Un árbol con dos ficheros: `a.txt` (los dos fragmentos, 13 000 bytes) y `b/c.bin` (el segundo) |

- El **segmento** es exacto byte a byte: un escritor debe producir esos mismos 232 bytes.
- El **paquete** es exacto salvo el *frame* zstd: otra versión de zstd puede comprimir los 10 000 bytes de otra forma igual de válida, así que un escritor debe reproducir la cabecera, el blob sin comprimir y la estructura de la tabla, y un lector debe leer este fichero tal cual.
- El **árbol** se comprueba por su **contenido** (filas de `backup`, `files` y `dedup`), no por sus bytes: un fichero SQLite depende de la versión de SQLite que lo escribió. Un lector debe abrir este fichero y restaurar `a.txt` desde `pack-1.pack` con el SHA-256 de su fila.
