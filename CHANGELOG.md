# Changelog

Todos los cambios relevantes de Arka se documentan en este fichero.
El formato sigue [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/) y el proyecto usa [versionado semántico](https://semver.org/lang/es/).

## [Unreleased]

## [0.7.0] - 2027-01-01

### Añadido

- **Actualizaciones**: Arka avisa cuando hay una versión nueva (barra superior, panel rápido, menú de la bandeja y una notificación) y se actualiza desde Ajustes → **Actualizaciones**. Espera a que terminen las copias, comprueba la firma antes de instalar y se reinicia. Opcionalmente, «Instalar siempre automáticamente» lo hace sola con la ventana cerrada. Para llegar a esta versión hay que instalarla a mano una última vez.
- **Esquema**: las copias activas destacan con partículas en su ruta, este equipo y las métricas se siguen viendo al alejar el mapa, y los mapas con muchas tareas tienen un índice con buscador.

### Cambiado

- **Animaciones y controles**: botones, pestañas, diálogos y barras de transferencia se ven y se mueven igual en todas las vistas.
- **Esquema**: las versiones guardadas y el espacio ocupado de cada recurso se ven en su panel, ya no en el nodo.

### Seguridad

- Se actualiza `zbus` para cerrar RUSTSEC-2026-0752 (bloqueo de un servicio D-Bus).

## [0.6.0] - 2026-12-31

### Cambiado

- **Tema**: todas las vistas usan los mismos tamaños, colores, superficies y animaciones.
- **Textos en cada sistema**: en Windows y Linux ya no aparecen «este Mac», «Finder», «⌘K», rutas `/Users/…` ni el llavero de macOS, tampoco en los mensajes y sugerencias que vienen del programa.
- **Destino por defecto**: en Windows y Linux se llama «Este equipo». Las instalaciones existentes se renombran al abrirlas, salvo que se le hubiera puesto otro nombre.

### Corregido

- **Contraste**: textos por debajo del mínimo AA.
- **Interfaz**: tablas que se salían a 1100 px, parpadeo oscuro al arrancar con el tema claro, animaciones en bucle que seguían con movimiento reducido o la ventana oculta, y tarjetas de Servidores que saltaban entre grupos al entrar.
- **Windows**: al restaurar se aceptan rutas `C:\…`.
- **Linux**: la barra superior ya no deja el hueco de los botones de macOS.
- **Restaurar desde Windows**: Arka y `arka-restore` ya abren las versiones con nombres que Windows no admite (`:`, `\`, `?`, `NUL`…). En un servidor se restauran con su nombre; en una carpeta de Windows, con otro equivalente (`a:b` → `a%3Ab`) y un aviso.
- **Descargar desde el explorador en Windows**: un fichero del servidor con uno de esos nombres se guarda con otro equivalente; antes podía quedar oculto o escribirse fuera de la carpeta elegida.

## [0.5.1] - 2026-12-30

### Corregido

- **Copias incrementales**: un fichero con `:` o `\` en el nombre (habituales en Linux: los buzones Maildir usan `:2,S`) impedía abrir la versión entera, que constaba como correcta. Ahora se restaura, también la de copias ya hechas y con `arka-restore`.
- **Copias en zip**: un fichero con una barra invertida en el nombre se guarda y se restaura con su nombre (antes se omitía con un aviso). Si un nombre no se puede guardar, la copia falla e indica cuál es, en vez de darse por buena (#168).
- **Restaurar una selección**: elegir en el árbol un fichero o una carpeta con caracteres de patrón en el nombre (`[id]`) ya lo restaura.

## [0.5.0] - 2026-12-29

### Añadido

- **Reparar una versión**: cuando una copia no se encuentra, está dañada o no se pudo entregar, el botón **Reparar** (detalle de la tarea, panel del recurso y Registro) la vuelve a buscar y, si no está, la guarda otra vez desde otro destino que la tenga sana. Si ya no queda ninguna copia sana, lo dice y ofrece hacer una copia completa o continuar sin ella.

### Corregido

- **PostgreSQL**: al restaurar solo pasan los meta-comandos que escribe `pg_dump` (`\restrict`/`\unrestrict`); `\!`, `\o`, `\copy … from program` o `\i` de un volcado manipulado se descartan con aviso, sin tocar las barras invertidas de literales, funciones y comentarios.
- **Volcado de MySQL**: los valores numéricos cumplen una gramática real (`1-`, `1.2.3` o `e` se entrecomillan) y `DEFINER=` se quita solo en la cabecera del `CREATE`/`ALTER`, no dentro de un literal.
- **Logs de contenedores**: el UTF-8 se decodifica entre lecturas (una `ñ` partida ya no sale `�`), los trozos se agrupan y `tail` se limita a 10 000 líneas.
- **Contenedores de BD**: la salida de `docker exec` va a un sumidero y solo se guarda la parte acotada por `MAX_QUERY_OUTPUT`; una respuesta enorme ya no ocupa memoria sin límite.
- **Redis**: el `stderr` de `redis-cli --rdb` se drena en paralelo; un aviso de más de 64 KiB ya no cuelga la espera hasta la cancelación.
- **MongoDB**: el decodificador BSON limita la profundidad (110), así que una respuesta anidada a propósito no desborda la pila.
- **Temporales con secretos**: `PrivateDir` usa `create_dir` (no sigue un enlace simbólico plantado), permisos `0700` y ficheros `O_EXCL` `0600`.
- **Webhook de notificaciones**: solo `http(s)` y nunca direcciones `link-local` ni multicast (este equipo y la red local sí valen); uno que no vale ya no impide importar o recuperar la configuración.
- **Diagnóstico**: comprueba el llavero leyendo atributos, así que abrir Ajustes → Diagnóstico no dispara el aviso de permisos de macOS.
- **Cierre**: el outbox se para antes de la última pasada (no se publican eventos dos veces), el cierre ordenado usa un plazo total de 5 s y aborta lo que quede, y al cerrar la sesión del sistema se espera (8 s como mucho) a la limpieza de las copias en curso.
- **WebDAV**: un `href` que, tras decodificar (`%2e%2e` incluido), lleva `.`/`..` o sale de la colección se ignora; un servidor hostil ya no puede hacer que la retención o el movimiento borren ficheros fuera de la carpeta del destino.
- **FTP**: tras un `RETR` con `REST` que falla, la conexión vuelve al pool con `REST 0` (o no vuelve), así que la siguiente lectura no empieza en el offset viejo ni trunca el fichero en silencio.
- **SFTP**: si el servidor no acepta las fechas o los permisos, se avisa y el fichero restaurado se conserva; un metadato no puede borrar una escritura completa.
- **SQLite**: del esquema de una versión solo se ejecuta un `CREATE` por objeto, con módulos virtuales de SQLite; nada detrás de él llega a ejecutarse.
- **Estadísticas incrementales**: se rechazan unas estadísticas en las que lo leído y lo reutilizado suman más que el tamaño lógico (producían ratios sin sentido).
- **Destinos**: el agregado no deja que un destino no predeterminado pase a ser *Este Mac*; la edición de una tarea vuelve a comprobar que el volumen de origen no es el de un destino (antes, cambiar solo el volumen podía copiar el destino sobre sí mismo).
- **Cuota con repositorio incremental**: la observación parte de lo que el planificador deja tras la compactación, así que la basura del repositorio no emite un `DestinationQuotaExceeded` falso.
- **Cancelar**: cancelar una ejecución que acaba de terminar es un no-op; y un fallo al cerrar `Cataloging` o `Cleanup` (libro de fases) ya no marca `Failed` una ejecución con su versión registrada, ni la deja activa (su tarea no volvía a copiar hasta reiniciar Arka).
- **Progreso de destinos**: `items_total` de `Storing` es el total de destinos y no decrece (antes la UI veía 3, 2, 1…).
- **Copia previa de una restauración**: solo se hacen copias de las tareas de los elementos vivos; un elemento fallido o saltado ya no dispara una copia de algo que no se va a tocar.
- **Informe**: el asunto del email cuenta también las ejecuciones fallidas, las alertas abiertas y las versiones dañadas; un informe con alertas ya no dice «0 cosas que revisar».
- **Restaurar y exportar versiones incrementales**: el árbol se procesa en streaming (una versión de un millón de ficheros ya no duplica su índice en memoria) y la lectura comparte el token de la operación: cancelar detiene la descarga en curso, y el árbol se descarga al disco, nunca a memoria.
- **Copias incrementales locales**: la detección de cambios usa nanosegundos (y el inodo, el dispositivo y el `ctime` del fichero), así que un fichero reescrito en el mismo segundo con el mismo tamaño se vuelve a leer; las fechas con nanosegundos se guardan en el árbol (columnas aditivas: los árboles anteriores siguen leyéndose).
- **Cuota de un destino**: una copia zip corrupta (que ocupa espacio y no sirve para restaurar) se libera la primera; las incrementales dañadas no, porque se pueden reparar.
- **Mover la carpeta de un destino**: ya no pierde las claves ni las versiones de tareas borradas (también si el cifrado se desactivó después), comprueba cada fichero antes de borrar el original, nunca sustituye las claves de otro repositorio que haya en la carpeta nueva y rechaza sin tocar nada un destino con copias incrementales.
- **Transferencias**: el contenido del origen se comprueba antes de escribir nada, y una copia que ya estaba en el destino nuevo nunca se borra antes de tener otra comprobada que la sustituya.
- **Catálogo**: un destino caído o desmontado ya no se confunde con una versión inexistente al restaurar, explorar o «Versiones en las copias»: si ninguna copia se encuentra y un destino no respondió, se devuelve ese error para reintentar.
- **Reconstruir el registro**: un destino que no se pudo mirar (disco desconectado, servidor caído) ya no marca sus versiones como desaparecidas; una versión recuperada se marca en la copia encontrada (no en la primaria, que podía seguir marcada como perdida) y una versión cuyo índice nombra una tarea borrada ya no se cuelga de ella.
- **Índices extraídos**: la caché de índices es privada (`0700`/`0600`), única por destino y carpeta (sin colisiones entre dos copias con la misma ruta ni entre `a/b` y `a_b`), usa un temporal único por lectura (dos lecturas a la vez nunca publican un índice parcial) y se limpia y limita su tamaño.
- **Copias incrementales programadas**: una copia a un destino cifrado sigue sin pedir la contraseña después de perder la caché local; `.arka/key-age.epochs` (firmado con la clave de deduplicación) y los segmentos del destino demuestran que `key.age` ya tiene la clave de la instalación.
- **Repositorio deduplicado**: la adopción de un árbol de una ejecución interrumpida ya no borra un árbol válido cuando falta su `.sha256` o la caché local no conoce todos sus fragmentos: lo deja en el destino, lo anota como no confirmado y no lo adopta (borrarlo convertía sus paquetes en basura y perdía la copia).
- **Repositorio deduplicado**: una escritura que falla antes de su segmento borra solo los paquetes que ella creó; un paquete que ya estaba en el destino (caché perdida o parcial, otra escritura a la vez) se queda.
- **Repositorio deduplicado**: la presencia de todos los paquetes se comprueba **antes** de escribir el segmento, también al copiar entre destinos; un fallo ya no deja un segmento ni una caché que confirman paquetes inexistentes.
- **Repositorio deduplicado**: reemplazar el árbol de una copia es atómico (nada de borrar el anterior antes de escribir el nuevo), y un fallo de la copia no borra paquetes que ya existían.
- **Repositorio deduplicado**: un listado parcial del destino (un servidor que trunca, consistencia eventual) ya no olvida segmentos, paquetes ni fragmentos reales: un segmento solo se olvida cuando tampoco está al preguntar por él por su nombre.
- **Repositorio deduplicado**: el hilo que trocea y empaqueta ya no retiene el mutex del empaquetador mientras espera hueco en la cola de subida; con un destino lento u offline los demás workers no se bloquean.
- Al re-almacenar una copia en un destino que ya no cifra se olvida la clave anterior: su fichero vuelve a ser el `.zip` (antes se informaba un `.zip.age` inexistente).
- `TransferDestination` serializa la comprobación de otra transferencia activa y el guardado: dos peticiones simultáneas ya no encolan dos transferencias sobre los mismos destinos.
- Borrar una tarea cierra como fallidas (`PLAN_DELETED`) sus copias pendientes, que hasta ahora esperaban para siempre y mantenían la alerta de copias pendientes; no cuentan como fallos del destino.
- El instalador `.dmg` de macOS ya no muestra `.VolumeIcon.icns` (el arreglo de la 0.4.2 no llegó a aplicarse). A cambio, el `.dmg` ya no pide aceptar la licencia al abrirlo; la licencia GPL-3.0 sigue en el repositorio, en la app y en el instalador de Windows.
- **Arka ya no llena el disco con el log** cuando un volumen está montado dos veces (por ejemplo, la misma imagen de disco abierta dos veces: `/Volumes/X` y `/Volumes/X 1`, con el mismo UUID): cada lectura de los volúmenes lo tomaba por un volumen que se desmonta y se vuelve a montar, y el monitor de destinos volvía a leerlos al momento, en un bucle sin pausa que escribía miles de líneas por segundo. Ahora cada volumen cuenta una vez y el monitor no vuelve a leer los volúmenes al recibir un cambio.
- **Los logs ya no pueden llenar el disco**: `arka.log` escribe como mucho 50 MB al día y se conservan los 14 últimos días (antes se guardaban todos, sin límite de tamaño); el log de cada ejecución, como mucho 20 MB.

### Seguridad

- `serde_json` 1.0.157 (RUSTSEC-2026-0649 y RUSTSEC-2026-0650).
- `ecdsa`, `p521`, `zbus` y `serde` al día (RUSTSEC-2026-0662 y RUSTSEC-2026-0724).

## [0.4.2] - 2026-12-06

### Corregido

- **macOS ya no pide permiso al llavero varias veces seguidas**: guardar o borrar un secreto ya no lee antes su contenido (cada escritura costaba un aviso más), y si se deniega o cierra el aviso, Arka no vuelve a preguntar por cada contraseña que lee al arrancar (espera 5 minutos; guardar una contraseña sí pregunta al momento). Tras actualizar, macOS sigue preguntando una vez: «Permitir siempre» lo evita hasta la siguiente versión.
- El instalador `.dmg` de macOS ya no muestra el fichero `.VolumeIcon.icns` junto a Arka y Aplicaciones.
- El icono de macOS sigue la rejilla de Apple (forma de 824 px centrada en 1024, opaca): macOS 26 ya no lo encierra en un marco gris en el Dock y el Finder.

## [0.4.1] - 2026-12-06

### Cambiado

- **Fechas con `jiff`** en lugar de `chrono` (sin mantenimiento, RUSTSEC-2026-0543) en todo el workspace, a través del crate `arka-time`. Los formatos guardados no cambian.
- **La programación sigue la zona horaria del sistema** sin reiniciar Arka: si el equipo cambia de zona (un portátil de viaje), las próximas copias, las vistas previas y la retención GFS usan la nueva.
- **Cambio de hora de primavera**: una copia programada en la hora anterior al salto (p. ej. `30 1 * * *` el último domingo de marzo en Madrid) ya no se ejecuta dos veces (01:30 y 03:00), y una franja de verificación que empieza dentro de la hora que no existe se dibuja desde el final del salto.

### Corregido

- Las programaciones cron con un paso desde un valor (`0/15 * * * *`), que la interfaz acepta, se siguen leyendo con croner 5.
- Las fechas de ficheros anteriores a 1970 con fracción de segundo ya no pierden la fracción en el listado temporal (evitaba releerlos en cada copia incremental).
- **Bastión SFTP (`ProxyJump`)**: la contraseña o frase de paso del bastión se lee del llavero (un bastión con contraseña no conectaba nunca); la salud sondea el bastión en vez del servidor (salía *Sin conexión* y bloqueaba «Copiar ahora»); la terminal, git, los scripts, el espacio libre y SQLite por SSH pasan por el bastión.
- Docker, Redis y los túneles de BD ya no pueden usar las credenciales de un acceso SFTP que va por bastión (se conectaban directamente al host y podían guardar la huella de otra máquina); el asistente de destinos no ofrece copiar el acceso de un servidor con bastión. Un túnel de MongoDB con las credenciales SFTP exige el acceso SFTP.
- El esquema refleja al momento los destinos de una tarea y el candado de tránsito al cambiar los accesos de un servidor.
- La interfaz ya no se queda con datos viejos cuando llega un cambio mientras recarga una consulta, ni pierde invalidaciones si el puente se retrasa.
- Los nodos del esquema ya no se quedan a medio animar, y el sondeo de volúmenes se reanuda al volver a mostrar la ventana.
- Los límites de ancho de banda se guardan exactos al reabrirlos (y se pueden escribir en B/s y GB/s); el XSD acepta el mínimo de 64 KB/s.
- El sincronizador respeta su espera entre reintentos (un pendrive con una copia fallida se reintentaba cada 5 min) y no revisa destinos desactivados; el outbox reintenta un fallo a los 2 s.
- El espacio de los repositorios incrementales cuenta la versión recién guardada.
- La lista de ficheros virtualizada conserva el foco y el teclado; «Usar N min» solo se ofrece con una estimación mayor que el tiempo máximo actual.

### Documentación

- README, banner y capturas con el logo nuevo y las funciones de la 0.3 y la 0.4.

## [0.4.0] - 2026-12-06

### Añadido

- **Logo e iconos nuevos**: el barco de carga sustituye al antiguo logo en la app, la barra superior, el Dock, Windows y Linux.
- **SFTP a través de un bastión (`ProxyJump`)**: un acceso SFTP puede saltar por otro servidor con su propio login y su propia huella TOFU; también al importar desde `~/.ssh/config`.
- **Destinos SFTP/FTP a la altura de los accesos de servidor**: clave privada o contraseña, «Usar el acceso SFTP de…», FTPS implícito en el 990, huella obligatoria con «Probar» automático, exploración de la carpeta remota antes de guardar y selector de clave privada.
- **Velocidades legibles**: la app muestra B/s, KB/s, MB/s o GB/s según el valor (nunca «0 MB/s»), y los límites de ancho de banda se pueden escribir en KB/s; el mínimo pasa a 64 KB/s en la UI y en el dominio.
- **Llavero único en macOS**: todos los secretos viven en un solo elemento del llavero, así que macOS pide permiso una vez por sesión en vez de una vez por contraseña; listar destinos ya no lee secretos.
- **Asistentes más accesibles**: foco en el título del paso, «Paso N de M» anunciado, Enter para avanzar, todos los errores del paso visibles y confirmación antes de descartar cambios.
- **Formularios más claros**: retención en lenguaje natural, tiempo máximo sugerido según la estimación, aviso del destino principal junto a su tarjeta, palabra del nivel de velocidad, «Cancelar» en el espacio máximo y `validateGlob` fuera del mock.
- **Arrastrar servidores entre grupos** en la pantalla Servidores, con eventos de puntero compatibles con el arrastre de ficheros del sistema.
- **SQLite 3.54**: `sqlx` 0.9 y `rusqlite` 0.43 empaquetan SQLite 3.54.1; se retira la excepción de `deny.toml` por RUSTSEC-2026-0459.

### Rendimiento

- **Arranque mucho más ligero**: pantallas, hosts, terminal y paleta se cargan en diferido y el backend simulado solo en modo mock. El JS inicial baja de ~3,48 MB a ~1,68 MB (~1,01 MB a ~0,56 MB gzip) y el chunk principal de ~2,0 MB a ~185 kB.
- **Copias de ficheros en streaming**: el listado se vuelca a un fichero temporal acotado y el índice se escribe por lotes mientras se comprime; `export_zip` copia el índice sin leerlo entero.
- **El outbox se compacta**: tras proyectar y despachar, se conserva solo la última telemetría necesaria para reconstruir los read models, con índices para la compactación y la actividad.
- **Menos trabajo por consulta**: `GetDedupRepository` tiene su propia clave, se comprueba barato si hay incrementales, `quota_inputs` se filtra por destino, el esquema guarda tránsito/destinos/volumen en `rm_resources` y `RepositorySpace` se cachea.
- **Invalidaciones agrupadas y actividad por cursor**: ráfagas de eventos se agrupan en 150 ms y la actividad pagina por `(ts, id)` sin `OFFSET` ni `COUNT(*)`.
- **CPU en reposo**: la salud se comprueba por TCP/banner sin credenciales ni llavero, los volúmenes de macOS usan `getfsstat` en vez de `/sbin/mount` cada 2 s, `system_profiler` va en segundo plano, los muestreadores duermen en `Notify`, el outbox se sondea cada 60 s y la ventana oculta pausa refetch/rAF/progreso. El esquema ya no se reconstruye cada 5 s ni en cada sonda.

### Corregido

- Un destino que había quedado en error (`Unavailable`) vuelve a «Conectado» tras una entrega correcta o la siguiente reconciliación periódica de volúmenes, aunque nunca se haya desmontado.
- La lista del explorador de ficheros ya no monta miles de filas y el selector de restauraciones de la bandeja es estable.
- El asistente de restaurar cabe en la ventana mínima y el de destinos no deja avanzar sin confirmar la huella.

## [0.3.3] - 2026-12-05

### Añadido
- **Unidades de red en Windows**: Arka lista las unidades asignadas (`Z:\`) y las carpetas compartidas (`\\servidor\recurso`) junto a los volúmenes, sin duplicarlas y sin mostrar las conexiones desconectadas.
- **Copias de webs por SFTP**: los ficheros pequeños se leen por lotes acotados de hasta ocho, con un solo escritor ZIP y caída a lectura normal si el servidor rechaza la concurrencia. Una web de 1 GB en 100.000 ficheros tarda 20 minutos con 20 ms de RTT (antes, más de 1,8 horas).
- **Bases de datos MySQL**: las columnas **Tamaño** y **Tablas** de Servidores → Bases de datos muestran el tamaño real y el número de tablas.
- **Tareas de ficheros**: aceptan rutas de Windows (`C:\datos`) y las normalizan a la forma interna `/C:/datos` para la vista previa, el explorador y la búsqueda del volumen.

### Corregido
- Una lectura SFTP que deja de avanzar se detecta en 60 segundos y muestra la ruta y el motivo, en lugar de quedarse horas; la sesión se descarta y el reintento abre una nueva.
- El progreso de una copia no retrocede al cambiar la estimación entre fases, no llega al 100 % antes de terminar y muestra el intento, los ficheros por segundo y la velocidad real.
- Un directorio rechazado por concurrencia se reintenta en serie en lugar de saltarse su subárbol.
- Se retiran la tarjeta «Cifrado · fase 2» del asistente y el botón «Exportar» desactivado del Registro: el cifrado se elige en cada destino.
- Se actualiza `pin-project-lite`, que estaba retirado del registro.

## [0.3.2] - 2026-11-30

### Cambiado
- **Dar de alta un servidor es ahora un asistente guiado**, paso a paso, en lugar de un formulario con todos los accesos a la vez: primero el alias y el host (con «Es este equipo»), después «¿Qué quieres configurar?» con una tarjeta por acceso (SFTP, FTP, carpeta de este equipo, MySQL/MariaDB, PostgreSQL, MongoDB, Redis, SQLite y Docker), los pasos de ese acceso con «Probar» al final —la huella SSH o el certificado TLS (de FTPS o de la base de datos) se confirman dentro del flujo— y, al terminar, «Añadir otro acceso», «Finalizar» o «Crear una tarea de copia».
  - Arka deduce lo que puede: el puerto de cada protocolo, el usuario del acceso anterior y el usuario y la contraseña de SFTP para la base de datos.
  - El túnel SSH de una base de datos usa el acceso SFTP del servidor si ya lo tiene; si no, el inicio de sesión SSH que escribes se guarda también como acceso SFTP, así que no hay que repetirlo.
  - «Añadir acceso» en la tarjeta y en el detalle del servidor abre el asistente en la elección del acceso, y «Cambiar» en cada acceso del detalle abre sus pasos ya rellenos.
  - Intro avanza, el foco va al título de cada paso, los errores dicen qué hacer, ir atrás no pierde lo escrito y cerrar pregunta antes de descartar lo que no se ha guardado.
- Mientras **prepara una copia**, Arka dice qué está haciendo (conectando, listando, estimando la base de datos, comprobando el destino o ejecutando el script previo) y cuánto lleva encontrado («12 340 ficheros · 1,2 GB» y la carpeta actual) en lugar de quedarse en «0 %». Listar una carpeta grande por SFTP es además mucho más rápido.
- **Restaurar empieza por lo seguro**: una base de datos se restaura por defecto en una base de datos nueva y los ficheros que ya existen se saltan. Sobrescribir ficheros en el servidor pide, como reemplazar una base de datos, escribir la ruta para confirmarlo, con el número de ficheros que ya están allí.
- El **candado** de la conexión de una base de datos tiene ahora tres estados: cerrado si va cifrada a un servidor comprobado, cerrado con un aviso si va cifrada pero nadie ha comprobado su certificado, y abierto si va (o puede ir) sin cifrar.

### Corregido
- En **Windows**, Arka ya no abre una ventana de consola detrás de la aplicación (cerrarla cerraba Arka), ni la abren las herramientas que usa por debajo (`pg_dump`, `mongodump`, `git`, los scripts…).
- Una copia cancelada o que superaba su tiempo máximo podía dejar **un destino bloqueado** hasta reiniciar Arka, y las copias siguientes a ese destino esperaban para siempre.
- La **compactación** de un destino con copias incrementales ya no puede empezar mientras se lee una versión (una restauración, una exportación a zip, el explorador de datos o una prueba de restauración), que antes podía fallar a medias.
- La limpieza de restos de un destino ya no borra los ficheros de una copia que todavía se está entregando.
- Proteger una versión mientras la retención decidía podía perderse, y una copia recién entregada podía volver a quedar pendiente.
- El sincronizador comprueba la huella de la versión antes de entregarla a otro destino: una copia dañada ya no se extiende a las demás, se marca como corrupta y se usa otro destino que la tenga sana.
- Si Arka no podía leer su propia base de datos al guardar una copia en otro destino, la ejecución fallaba y borraba la versión ya guardada; ahora esa copia queda pendiente y se entrega después.
- Una restauración en una base de datos nueva que fallaba podía borrar una base de datos con el mismo nombre que no había creado Arka. Ya no, y dos restauraciones no pueden escribir a la vez en la misma base de datos o carpeta.

### Seguridad
- **Arka no envía la contraseña a un servidor cuya huella no has confirmado.** Al probar un acceso SFTP, el túnel SSH de una base de datos, Docker por SSH o un destino SFTP o FTPS nuevo, la prueba se detiene en cuanto el servidor presenta su huella o su certificado; al confirmarla, la prueba se repite sola e inicia sesión.
- **Las bases de datos con TLS fijan su certificado** la primera vez, como FTPS: MySQL/MariaDB, PostgreSQL y MongoDB conectados directamente comprueban en cada conexión que el certificado es el confirmado (o de una autoridad pública) antes de enviar las credenciales, y con un certificado confirmado nunca vuelven a conectar sin cifrar. Los accesos que ya tenías siguen funcionando como antes hasta que pruebes el acceso y confirmes su certificado.
- Las instantáneas de la configuración y las claves guardadas en los destinos llevan una firma: «Recuperar desde mis copias» rechaza las que se hayan modificado.
- Los logs ocultan contraseñas, tokens y credenciales que aparezcan en mensajes de error o en la salida de las herramientas.
- El panel de la barra de menús solo puede usar las órdenes que necesita, `docker exec` rechaza nombres de bases de datos y tablas que podrían tomarse como opciones, y restaurar en Windows rechaza nombres de fichero no válidos en ese sistema.
- La contraseña de una configuración exportada con secretos pide la misma fortaleza que la de un destino cifrado.
- `RECOVERY.md` explica cómo comprobar la copia de `arka-restore` con las huellas de la publicación.

## [0.3.1] - 2026-11-30

La versión 0.3.0 no llegó a publicarse: sus cambios van en esta.

### Añadido
- **Copias incrementales deduplicadas** para las tareas de ficheros: en el asistente, en *Opciones*, se elige entre «Copia completa (zip)» (como hasta ahora, y la opción por defecto) e «Incremental deduplicada». En modo incremental, cada copia solo lee los ficheros que han cambiado y solo guarda los trozos nuevos, así que una carpeta grande que apenas cambia se copia en segundos y ocupa una fracción del espacio. Cada versión se sigue viendo y restaurando entera, y de vez en cuando (cada 30 días por defecto) se leen todos los ficheros para no fiarse solo de las fechas. Arka la recomienda en carpetas grandes, pero nunca la activa sola.
  - Funciona en todos los destinos (este Mac, discos, pendrives, NAS, SFTP, FTP, S3 y WebDAV), también **cifrados**: las copias programadas no necesitan la contraseña, y restaurar descarga solo lo que hace falta.
  - Las copias a otros destinos de la tarea envían solo lo que les falta; un pendrive que vuelve a conectarse recibe solo lo nuevo.
  - La retención borra versiones como siempre, y la **compactación** recupera después el espacio que ya no usa ninguna versión, en un orden que no pierde nada aunque se corte. Arka la lanza sola cuando merece la pena, o con «Compactar ahora» en el panel del destino.
  - La verificación periódica revisa los trozos guardados poco a poco; si encuentra uno dañado, marca solo las versiones afectadas, la siguiente copia lo repara, y «Reparar» lo trae de otro destino que lo tenga sano.
  - «Exportar como zip…» en el Registro convierte una versión incremental en un zip normal de Arka.
  - El Registro, el esquema y la lista de tareas marcan las versiones y tareas incrementales, con lo que se guardó de nuevo en cada copia; el panel del destino muestra lo que ocupa de verdad frente a lo que guardan sus versiones, el ahorro y lo pendiente de compactar.
- **`arka-restore`, para recuperar las copias sin Arka**: una herramienta de línea de órdenes que se publica en cada release para macOS, Windows y Linux (con su huella SHA-256) y que Arka deja también en `.arka/dedup/tools/` de cada disco o pendrive de destino. Lista las tareas y versiones de una carpeta de copias, muestra los ficheros de una versión incremental y la restaura entera o solo lo que elijas, comprobando cada fragmento y el SHA-256 de cada fichero. Si el destino está cifrado pide la contraseña (sin mostrarla) o las 24 palabras de la clave de recuperación. Las versiones zip las copia, descifradas si hace falta. `RECOVERY.md` y la hoja de recuperación explican cómo usarla.
- **Límite de ancho de banda**: en Ajustes → *Red*, en el panel de cada destino de red y en el editor de cada servidor, con franjas horarias (por ejemplo, 1 MB/s de 8:00 a 20:00 y sin límite el resto). Si se juntan varios, manda el más estricto, y un cambio afecta también a las copias en curso. Este equipo y los discos locales nunca se limitan; las bases de datos de un servidor, solo si se marca. La velocidad medida de los destinos no cuenta las copias limitadas, y el tiempo restante tiene en cuenta el límite.
- Al **exportar la configuración** se pueden elegir también destinos que no usa ninguna tarea (por ejemplo, un pendrive aún sin asignar); «Recuperar desde mis copias» dice cuántos destinos trae.

### Corregido
- **Reconstruir el registro** con copias cifradas que el catálogo del destino no describe: si el destino está desbloqueado, Arka las descifra en una carpeta temporal y las describe; si está bloqueado, siguen como ilegibles pero el diálogo dice cuántas son y que hay que desbloquear el destino y volver a reconstruir.
- Con **MinIO** y otros S3, Arka no encontraba las subidas por partes que deja a medias una copia interrumpida, así que no las limpiaba.

## [0.2.1] - 2026-11-29

### Añadido
- **La configuración exportada lleva los destinos**: los discos, pendrives, NAS, servidores SFTP/FTP, buckets S3 y carpetas WebDAV, con su espacio máximo y, si cifran, sus claves públicas (las contraseñas, como las de los servidores, no viajan o viajan cifradas). Cada tarea lleva sus destinos (el principal y las copias, con su retención), sus scripts antes y después de la copia y sus condiciones de ejecución; los ajustes llevan las condiciones generales. También viajan las tareas «Al conectarlo» de un pendrive o disco externo. Al importar, un destino que ya existe en el mismo sitio se reutiliza en vez de duplicarse, y un destino cifrado sigue abriéndose con su contraseña. «Recuperar desde mis copias» recupera todo esto.
- **Carpeta en el acceso «Este equipo»**: al dar de alta un servidor local se puede elegir allí mismo la carpeta (con «Elegir carpeta…» o escribiendo la ruta), también en un pendrive o disco externo, que se reconoce aunque se conecte con otro nombre. La tarjeta y el detalle del servidor la muestran, el asistente de tareas y el explorador de ficheros empiezan en ella, y al guardar un servidor nuevo se ofrece «Crear tarea de esta carpeta». La exportación de la configuración y «Recuperar Arka» la conservan.
- **Usar el usuario y la contraseña de otro acceso**: al añadir o editar un acceso MySQL, PostgreSQL, MongoDB, Redis o FTP en un servidor que ya tiene SFTP (o FTP) con contraseña, se ofrece «Usar el usuario y la contraseña de SFTP», activado por defecto, con la opción de escribir otros. Es una referencia, no una copia: un solo elemento en el llavero (menos avisos de macOS) y, si cambias la contraseña de SFTP, cambia para los dos. No se puede quitar el acceso del que dependen otros, y la exportación de la configuración y «Recuperar Arka» conservan la referencia.
- **Esquema en modo Radial**: con el conmutador *Convergente | Radial* de la esquina, Este Mac pasa al centro y los servidores se colocan en círculo a su alrededor, con sus recursos como satélites entre ellos y el Mac. Los grupos se ven como sectores del anillo en su color, con su etiqueta para plegarlos, y los destinos en un arco a la derecha. Las líneas, partículas, candados y estados son los de siempre. Ideal para pocos servidores y para presentarlo en una pantalla. El modo elegido se recuerda, y cada modo guarda su propia disposición (lo que muevas, lo que pliegues y el encuadre), con su botón *Restablecer*.

### Cambiado
- Al **editar una tarea de ficheros** ya se pueden cambiar sus filtros (incluir y excluir) y si usa los `.arkaignore` y los `.gitignore` del origen, con la misma vista previa de lo que se copiará que al crearla. La carpeta no cambia; las copias en curso terminan con los filtros de antes.
- La pestaña **Bases de datos** muestra también las bases de datos de **MongoDB** (con la instancia entera), las instancias de **Redis** y los **ficheros SQLite** que copian tus tareas, cada uno con el icono de su motor, su tamaño y si alguna tarea lo copia. «Crear tarea» abre el asistente con ese motor (o ese fichero) ya elegido.
- **Menú «Servidores» en la barra superior**: las vistas de los servidores (la lista de servidores, Git, Bases de datos y Contenedores) se agrupan en una sola entrada **Servidores ▾**, y la barra queda en Esquema, Tareas, Registro, Servidores, Destinos y Restaurar. El menú se abre con un clic o con el teclado, y «Servidores» se marca cuando estás en cualquiera de sus vistas. Además trae **Explorador de ficheros…** y **Terminal…**: eligen el servidor (los que no pueden aparecen desactivados con el motivo) o lo abren directamente si solo hay uno posible.

### Corregido
- **Reconstruir el registro** desde un destino SFTP o FTP ya no depende de su catálogo (`.arka/catalog.json`): si falta o no se puede leer, Arka recorre sus carpetas y describe cada copia con su índice o, si no lo tiene, con el manifiesto de la copia, como ya hacía en discos y pendrives. Las copias cifradas sin entrada en el catálogo siguen saliendo como ilegibles.
- Los **scripts antes y después de la copia** y las **condiciones de ejecución** propias de una tarea no se guardaban en la base de datos: al reiniciar Arka la tarea volvía a no tenerlos.
- Un servidor con solo accesos de este equipo (carpetas locales y Docker local) ya no exige un host: si se deja vacío, es este equipo. En cuanto se añade un acceso de red, vuelve a ser obligatorio.
- **Calendario de copias**: una copia de pocos minutos ya no sale como una pastilla con el icono cortado. Cada bloque tiene un ancho mínimo con su icono entero y centrado (empieza a su hora exacta), muestra el nombre de la tarea cuando cabe (si no, en la descripción emergente) y los bloques que se tocarían se apilan en otra fila en vez de taparse.

## [0.2.0] - 2026-11-29

### Añadido
- **Destinos en la nube**: Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, MinIO y cualquier almacenamiento compatible con S3, y servidores **WebDAV** como Nextcloud. El asistente rellena el endpoint de cada proveedor, las claves se guardan en el llavero y las copias grandes se suben por partes; si una subida falla o se cancela, no queda nada a medias. Se pueden cifrar como cualquier otro destino, y en S3 se puede fijar un espacio máximo (S3 no informa del espacio libre).
- **Pruebas de restauración**: Arka comprueba de vez en cuando que las copias se pueden recuperar de verdad. Una base de datos se convierte a una copia temporal (o se restaura en un servidor de pruebas, nunca en el original) y se comparan sus tablas y filas; de una copia de ficheros se extrae una muestra y se comprueba la huella de cada fichero. Por defecto cada 30 días por tarea, en las horas de poca actividad, o con «Probar restauración» en el Registro. Si una prueba falla, aparece una alerta.
- **Bases de datos SQLite**: una tarea puede copiar un fichero SQLite de este equipo (también en un pendrive o disco externo) o de un servidor por SFTP, con una copia coherente aunque la aplicación esté escribiendo. Se restaura a un fichero nuevo o sobre el original, y se puede explorar con el explorador de datos.
- **Gráficas**: en el panel de cada recurso, la evolución del tamaño, la duración y el resultado de sus copias (30 días, 90 días o un año); en el panel de Este Mac, el espacio por servidor y tarea, su crecimiento y una previsión de cuándo se llenará.
- **MongoDB y Redis** como orígenes: MongoDB con `mongodump` (una base de datos o la instancia entera, directo o por túnel SSH) y restauración con `mongorestore`; Redis copiando su fichero RDB por SSH o por la red, con una restauración guiada que no sustituye nada sin avisar.
- **Volúmenes Docker** como origen: se copia el contenido de un volumen de un servidor por SSH, opcionalmente con sus contenedores en pausa durante la copia (siempre se reanudan, también si la copia falla o se cancela).

## [0.1.4] - 2026-11-29

Las versiones 0.1.2 y 0.1.3 no llegaron a publicarse: sus cambios van en esta.

### Añadido
- **Vistas de detalle** de una tarea, de un servidor y de una base de datos: al pulsar una fila o una tarjeta se abre su propia pantalla, con su estado, su historial y sus acciones. Atrás y adelante funcionan.
- **Pestaña Git**: todos los repositorios de todos los servidores en una tabla; cada fila abre la vista Git.
- **Pestaña Bases de datos**: todas las bases de datos de todos los servidores, con su tamaño, sus tablas y si alguna tarea las copia («Sin copia» con «Crear tarea»).
- **Túnel SSH más fácil**: por defecto va al mismo servidor (la base de datos en `127.0.0.1`), puede reutilizar las credenciales SFTP y se configura en cuatro pasos con «Probar SSH».
- El panel de **Este Mac** muestra todos los destinos, y los **indicadores** de arriba del esquema llevan a su sitio.

### Cambiado
- **Ajustes** y **Notificaciones** tienen «← Volver» (también con Escape), y el logo lleva al Esquema.
- En macOS, los botones de la ventana quedan centrados en la barra superior.

### Corregido
- En el **Registro**, la fila desplegada se cierra al pulsar fuera.
- **macOS ya no pide la contraseña del llavero una y otra vez**. Arka lee cada contraseña del llavero una sola vez por sesión (antes la releía en cada comprobación de salud, de espacio o de copia), y a partir de esta versión la app se firma con su propio certificado, de modo que tras pulsar **Permitir siempre** las versiones nuevas conservan el acceso. Gatekeeper sigue avisando de que el desarrollador no está identificado, porque el certificado no es de Apple.
- **Windows**: las copias de ficheros de un servidor Linux conservan sus permisos (antes se perdían al crear el zip).
- **Windows**: el acceso Docker local funciona con Docker Desktop.
- **Windows**: cada copia de una carpeta local lee de su propia instantánea del disco (VSS). Antes podía reutilizar la de otra copia en curso y guardar los ficheros como estaban un rato antes.
- **Windows**: se detectan los repositorios Git de *Este equipo* (antes fallaba porque Windows no tiene `find`) y las rutas de las versiones ya no mezclan `/` y `\`.

## [0.1.1] - 2026-11-28

### Corregido
- **Panel rápido cortado en pantallas de alta densidad** (Retina y pantallas con escala en Windows): el panel de la barra de menús salía a la mitad de su tamaño y cortaba el texto («Todo al día · 3 tare…», «28 GB libres en es…»). Ahora se calcula con la escala de la pantalla donde está el icono, también con varias pantallas de escalas distintas.
- **Icono de la barra de menús sin parpadeo**: mientras se copia, el icono ya no se anima. Cada estado es una imagen fija con un pequeño punto de color: verde copiando o restaurando, rojo con una alerta crítica y ámbar con un aviso; la pausa conserva sus dos barras y el reposo, el barco solo. En macOS el barco sigue el color de la barra (clara u oscura). El *tooltip* sigue diciendo el estado con texto.
- **Espacio libre en Windows**: la vigilancia del espacio daba por desaparecidas las carpetas locales de las tareas; ahora las mide bien.

### Cambiado
- Las versiones publicadas incluyen la suma SHA-256 de cada instalador (`.sha256` y `SHA256SUMS.txt`) para comprobar la descarga.
- Los instaladores ya no incluyen la herramienta interna que genera los tipos de la interfaz, y la versión publicada ya no adjunta los archivos del actualizador automático, que todavía no está activado.

## [0.1.0] - 2026-11-28

Primera versión pública.

### Añadido

#### Copias
- **MySQL/MariaDB** con volcado nativo dentro de una transacción consistente (sin `mysqldump`), incluidas vistas, rutinas, triggers y eventos, con selección de tablas y exclusión de datos.
- **PostgreSQL** con `pg_dump` y restauración con `psql`.
- **Túnel SSH** para bases de datos que solo escuchan en el servidor.
- **Ficheros** por SFTP, FTP/FTPS o desde carpetas locales, con filtros *glob*, ficheros `.arkaignore` (y, opcionalmente, `.gitignore`) y compresión en *streaming*.
- **Orígenes en volúmenes extraíbles** reconocidos por su UUID y programación «Al conectarlo».
- **Bases de datos en contenedores Docker** (MySQL/MariaDB y PostgreSQL) con `docker exec`.
- **Versiones `.zip` verificadas** (CRC y SHA-256) con `manifest.json`, escritura atómica e **índice de la versión**: informe, búsqueda de ficheros en todas las versiones y comparación entre versiones.

#### Destinos y retención
- **Varios destinos por tarea** (este equipo, discos externos, pendrives, NAS, SFTP y FTP/FTPS), con un principal y copias, **copias pendientes** y un sincronizador que las entrega al volver el destino.
- **Cifrado con contraseña por destino** (`age`), clave de recuperación de 24 palabras y hoja de recuperación; recuperable sin Arka con la CLI `age`.
- **Retención** por tarea y por destino: últimas N, últimos D días, GFS, espacio máximo, mínimo garantizado y versiones protegidas. Una copia fallida nunca borra versiones.
- **Espacio máximo por destino**, **transferencia** de un destino a otro y **velocidad medida** de los destinos con recomendación del principal.
- **Recuperar Arka desde las copias**: instantánea de la configuración en cada destino y asistente de recuperación.

#### Restauración
- Restaurar una **base de datos** (en la original o en una nueva, completa o por tablas), **ficheros** (en este equipo o en el servidor) o **un servidor a un momento**, con **copia previa** y botón para deshacer.
- **Explorador de datos**: un volcado convertido en una base SQLite temporal de solo lectura, con hoja de datos, filtros y SQL.

#### Programación y vigilancia
- **Tareas programadas** (cron, intervalo, selector visual o «Al conectarlo») en paralelo y aisladas, con límites de concurrencia, reintentos, recuperación de copias perdidas y **calendario** semanal.
- **Scripts antes y después** de cada copia, **condiciones de ejecución** y despertar del equipo.
- **Registro** de copias y de actividad, con mapa de calor, cronograma de fases y log por ejecución.
- **Centro de notificaciones**, notificaciones del sistema, webhook, email (SMTP) e **informe periódico**.
- **Verificación periódica** de las versiones, **reconstrucción del registro** y **vigilancia del espacio libre** en servidores y destinos.

#### Herramientas sobre los servidores
- **Contenedores Docker** por SSH: estado, consumo en vivo e histórico, grupos y acciones confirmadas (reiniciar, parar, arrancar y logs).
- **Explorador de ficheros** con subida y descarga, editor de texto con detección de conflictos y versiones anteriores de cada fichero.
- **Terminal** por SSH o local, y **vista Git** con grafo de commits y operaciones confirmadas.

#### Interfaz y sistema
- **Esquema vivo** con el estado de cada copia en su línea, grupos de servidores, colores e iconos propios, disposición personal y paleta de comandos.
- **Segundo plano**: icono en la barra de menús o el área de notificación con panel rápido, pausa de las copias, inicio con la sesión y anti-reposo.
- **Exportar e importar la configuración** en XML e **importar servidores desde `~/.ssh/config`**.
- **Seguridad**: secretos en el almacén del sistema (llavero de macOS, Administrador de credenciales de Windows o Secret Service en Linux) y verificación de huellas SSH y certificados FTPS (TOFU).
- Copia de ficheros abiertos en Windows con instantáneas **VSS**.
- Instaladores para **macOS** (`.dmg` universal), **Windows** (`.exe`) y **Linux** (`.AppImage` y `.deb`).

[Unreleased]: https://github.com/josAlba/Arka/compare/v0.7.0...HEAD
[0.7.0]: https://github.com/josAlba/Arka/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/josAlba/Arka/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/josAlba/Arka/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/josAlba/Arka/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/josAlba/Arka/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/josAlba/Arka/compare/v0.4.0...v0.4.1
[0.2.1]: https://github.com/josAlba/Arka/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/josAlba/Arka/compare/v0.1.4...v0.2.0
[0.1.4]: https://github.com/josAlba/Arka/compare/v0.1.1...v0.1.4
[0.1.1]: https://github.com/josAlba/Arka/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/josAlba/Arka/releases/tag/v0.1.0
