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
│   ├── RECOVERY.md                             cómo recuperar sin Arka (en claro)
│   ├── locks/<install-id>.json                 candado de escritura (en claro)
│   ├── packs/<aa>/<pack-id>.pack[.age]         paquetes de fragmentos
│   ├── index/<segment-id>.idx[.age]            segmentos del índice
│   └── tools/arka-restore-<so>-<arq>[.exe]     opcional: la herramienta de recuperación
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
- Un mismo id de fragmento puede aparecer en más de un paquete (tras una compactación interrumpida); cualquiera de sus copias vale.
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
  sha256       [u8; 32]              SHA-256 de todo lo anterior (texto, sin cifrar)
```

- Nombre: `<AAAAMMDDThhmmssZ>-<uuid v7>.idx` (`.idx.age` si el destino cifra).
- **El índice del repositorio es la unión de todos los segmentos.** Una entrada cuyo paquete ya no existe se ignora (otra copia del mismo fragmento puede estar en otro paquete).
- Si se pierden los segmentos, el índice se reconstruye leyendo la tabla final de cada paquete (`arka-restore check --rebuild-index`).

## 7. Árbol de la versión (`.tree.zst`)

El árbol **es** la versión: una base SQLite (el índice de la versión del SDD §12.3, `PRAGMA user_version = 3`, `PRAGMA application_id = 0x41524B41`) comprimida entera con zstd (un *frame*, nivel 9) y, si el destino cifra, cifrada después.

- Tablas: las de §12.3 (`backup`, `host`, `server`, `plan_snapshot`, `phases`, `files`, `db_tables`, `db_objects`, `warnings`, `log`, `ignore_files`) más:
  - `files.chunks BLOB`: los ids de sus fragmentos concatenados, en orden (`n × 32` bytes; vacío en un fichero vacío; `NULL` en carpetas, enlaces y ficheros no guardados);
  - `files.inode INTEGER`, `files.dev INTEGER`: solo en orígenes locales (detección de cambios);
  - `files.reused INTEGER`: 1 si se tomó del árbol anterior sin leerlo;
  - tabla `dedup(repo_id TEXT, key_id TEXT, parent_version TEXT, chunker TEXT, chunks_total INTEGER, chunks_new INTEGER, logical_bytes INTEGER, new_raw_bytes INTEGER, new_stored_bytes INTEGER, files_read INTEGER, files_reused INTEGER)`;
  - `backup.format = 'dedup'`.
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

El repositorio de código incluye `crates/dedup/tests/vectors/` con una clave fija, ficheros de entrada y los cortes, ids de fragmento, paquetes, segmentos y árboles esperados. Toda implementación de este formato (incluida `arka-restore`) debe reproducirlos byte a byte.
