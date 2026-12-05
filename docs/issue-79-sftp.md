# Copia de una web completa por SFTP (#79)

No se dispone del registro original. La oscilación observada al 18 % no identifica
por sí sola un bloqueo ni un reintento. Se pueden reproducir por separado la
amplificación de `READ` y el cambio del denominador de progreso al verificar el ZIP.

## Condiciones de referencia

Linux, OpenSSH (`sshd` y `ssh-keygen`), destino y staging en SSD local. El test crea
claves temporales y un servidor en un puerto no privilegiado de loopback:
`ForceCommand internal-sftp`, sin contraseña, ejecución remota ni reenvíos. El
gobernador de ancho de banda de Arka no tiene límites configurados. La prueba
con latencia retrasa las respuestas **20 ms** en una cola TCP acotada que permite
varias peticiones en vuelo. No hay pérdida ni limitación artificial de caudal.

- Pequeños: 500 carpetas bajo `vendor`, 200 ficheros de 10.000 bytes por carpeta.
- Grandes: 8 ficheros de 125.000.000 bytes. En ambos escenarios se alternan
  bloques de texto y datos pseudoaleatorios reproducibles.
- La duración empieza en `RunPlanNow` y termina en el estado terminal; incluye
  listado, lectura, ZIP, índice, verificación y entrega. La creación del árbol y
  el contraste posterior de SHA-256 no forman parte del tiempo de copia.
- **Presupuesto acordado:** 30 minutos para el árbol pequeño a 20 ms de RTT.

```sh
# Conteo de READ: 17 con la ventana de serie frente a 2 con el perfil pequeño.
cargo test -p arka-engines small_file_costs_one_data_read_and_one_eof

# Un escenario por proceso para poder medir la memoria de cada uno.
cargo test -p arka-infrastructure --test runtime_pipeline --no-run
# BIN es el ejecutable que imprime Cargo, no el propio cargo.
for caso in web_small web_large sample_20ms web_small_20ms refuses_extra_channel a_server_that_refuses_a_second_channel_reads_normally; do
  /usr/bin/time -f 'RSS máxima: %M KiB' "$BIN" "sftp_reference::$caso" --exact --ignored --nocapture
done
```

La RSS del proceso de prueba incluye también la comprobación de integridad.
No es el tamaño de los buffers de red: el inventario, el índice y el directorio
central del ZIP también consumen memoria (seguimiento en #57).

## Resultados

Medición del 5 de diciembre de 2026 en el equipo de referencia (12 núcleos, SSD
local, OpenSSH 9, build `--release`). «Antes» es la rama base `9b359dc`;
«después», esta rama. El presupuesto de 30 minutos aplica a la fila de 100.000
ficheros con 20 ms de RTT.

| Escenario | Antes | Después | Mejora | Ficheros/s | RSS máxima |
|---|---:|---:|---:|---:|---:|
| 1.000 × 10 KB, 20 ms RTT | 66,20 s | 11,72 s | 5,6× | 85,3 | 25 MB |
| 100.000 × 10 KB, 0 ms | 44,38 s | 43,72 s | ≈1× | 2.287,5 | 231 MB |
| 100.000 × 10 KB, 20 ms RTT | ≈1,8 h (extrapolado) | **1.205,3 s (20,1 min)** | — | 83,0 | 228 MB |
| 8 × 125 MB, 0 ms | — | 9,27 s | — | 0,9 | 31 MB |

A 0 ms de RTT la latencia por fichero no es el coste dominante y la mejora es
marginal; el cambio se nota en redes reales. El escenario de 100.000 ficheros a
20 ms no se ejecutó en la rama base porque, extrapolando el de 1.000 (misma ruta
de código), supera 1,8 horas; el presupuesto exige 30 minutos.

Los escenarios de 100.000 ficheros restauraron el ZIP y compararon el
SHA-256 de cada fichero. El de 20 ms de RTT terminó por debajo del presupuesto
de 30 minutos sin exclusiones ni ejecución remota.

## Interpretación del registro

Las líneas de fin de fase indican intento, duración, bytes y elementos. Con
`tracing` en nivel `trace`, `SFTP small file` separa apertura, lectura y cierre;
`ZIP entry including source read` mide la entrada completa en el escritor (para
entradas anticipadas, la red ya ha terminado). Ante un rechazo del segundo canal
o de las operaciones simultáneas, se registra el paso a lectura normal. Una
lectura, anticipada o en streaming, que no alcanza 1 KiB ni EOF en 60 s informa
de `SFTP READ` y de la ruta; esperar al compresor no consume ese plazo. La
política de la tarea determina los reintentos. Un nuevo intento vuelve a empezar.
