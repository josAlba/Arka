---
name: arka-theme
description: Tema visual de Arka (colores, tipografía, radios, superficies, primitivas, estados y animación). Úsala siempre que se cree, cambie o revise cualquier cosa de la interfaz en `ui/` (pantallas, componentes, estilos, clases de Tailwind, iconos, gráficos, transiciones, bucles o textos que dependan del sistema operativo), aunque el cambio parezca pequeño o nadie mencione el diseño.
---

# Tema de Arka

Aspecto de "sala de control": calma por defecto, color intenso y movimiento solo para lo que pasa ahora o necesita atención. Este fichero dice **cómo aplicarlo en el código**; el porqué está en el SDD §14 (estados de línea §14.3, tokens §14.5, animaciones §14.6).

Los valores viven en el código, no aquí. Antes de escribir, abre lo que vayas a usar:

| Qué | Dónde (`ui/src/`) |
|---|---|
| Colores, tamaños, radios, sombras | `design-system/tokens.css` |
| Alias de Tailwind, utilidades `duration-*`, `.num`, `.tnum`, `.glass` | `index.css` |
| Presets de animación | `design-system/motion.ts` |
| Bucles CSS | `design-system/loops.css` |
| Tonos de estado / de identidad | `design-system/tone.ts` / `design-system/identity.ts` |
| Primitivas | `design-system/primitives/` |
| Marco de pantallas y detalles | `shell/Screen.tsx`, `shell/DetailView.tsx` |

`design-system/theme.test.ts` comprueba el contraste y casi todas las reglas "nunca" de abajo. Si falla, usa el token; no añadas una excepción.

## Color

- **Nunca** un color en un componente (`#…`, `rgb()`, `bg-red-500`). Siempre un alias: `bg-bg-1`, `text-fg-2`, `border-border-1`, `bg-tint-warn`…
- **Texto**: `text-fg-1` principal, `text-fg-2` secundario, `text-fg-3` ayuda y etiquetas. `fg-3` ya es el mínimo legible (AA): no lo rebajes con opacidad (`text-fg-3/70`).
- **Estado, dos variantes**:
  - relleno, trazo o punto: `bg-ok`, `border-warn`, `TONE_COLOR[tone]`, `var(--line-*)`;
  - texto o icono: `text-ok`, `TONE_TEXT[tone]`, `var(--fg-ok)`. En el tema claro es más oscuro; con el de relleno no se lee.
- `accent` es para la acción principal, lo seleccionado y lo activado. `info`, para enlaces y foco. Una sola acción `primary` por vista.
- El estado **nunca** va solo en color: icono + texto (o `aria-label`). Usa `Badge`.
- **Identidad** (de quién es): `useIdentityTones`, `IdentityMark`. Nunca para expresar un estado; el gris es solo para lo desactivado.
- Los dos temas siempre: cada token de color nuevo se define en oscuro y en claro.

## Tipografía

| Clase | px | Uso |
|---|---|---|
| `text-2xs` | 11 | mínimo: cabeceras de tabla, metadatos, chips |
| `text-xs` | 12 | etiquetas, ayuda, badges |
| `text-sm` | 13 | texto de la interfaz, botones, títulos de sección en detalles |
| `text-md` | 14 | nombre de una fila, pestañas |
| `text-lg` | 16 | título de tarjeta, nodo o diálogo |
| `text-xl` | 20 | título de paso o de panel, cifras de KPI |
| `text-2xl` | 28 | título de pantalla, cifra protagonista |
| `text-3xl` | 40 | excepcional |

- Nunca `text-[13px]` ni `text-base`. Solo se libran los tamaños que escala el zoom del esquema (`LowDetail`, `MacNode`) y los glifos (`DestinationIcon`).
- Los títulos son `font-semibold`; el espaciado entre letras ya viene con `text-lg` y mayores.
- `.num` (monoespaciada): cifras sueltas en columna, rutas, hosts, hashes, código, logs.
- `.tnum` (fuente de la interfaz, dígitos fijos): **frases con números**, como "hace 4 min", "2 servidores · 3 tareas" o "21 GB libres de 64 GB".

## Superficies, radios y capas

| Superficie | Clases |
|---|---|
| Lienzo | `bg-bg-0` |
| Sección de una pantalla o tabla | `rounded-lg border border-border-1 bg-bg-1/60` |
| Tarjeta de un objeto (servidor, destino, nodo) | `rounded-node border border-border-1 bg-bg-2 shadow-node` |
| Flotante (menú, panel, diálogo, tooltip) | `border border-border-2 bg-bg-1 shadow-float` |
| Barra sobre contenido | `glass` |

- Radios: `2xs` 4 (casillas, celdas, teclas) · `xs` 6 (controles dentro de otro) · `sm` 8 (botones, campos) · `md` 12 (filas, menús) · `node` 16 · `lg` 20 (secciones, diálogos) · `group` 22 (contenedor de grupo) · `full` (píldoras). Nunca `rounded-[Npx]`, salvo marcas de 3 px o menos en leyendas.
- El estado de una tarjeta va en su borde izquierdo de 3 px y en el halo, nunca tiñendo la tarjeta entera.
- Capas: `z-10/20` dentro de un componente, `z-40` dock y paneles, `z-50` diálogos, menús y tooltips.
- Espaciado: la escala de Tailwind (`gap-2`, `px-5`), sin valores arbitrarios. La raíz mide 14 px, así que una unidad son 3,5 px: `h-8` = 28 px.

## Primitivas y estructura

- Antes de escribir un control, mira `design-system/primitives`: `Button`, `IconButton`, `Badge`, `Dialog`, `ConfirmDialog`, `Menu`, `Tabs`, `Segmented`, `Switch`, `Checkbox`, `Field` + `TextInput`, `Slider`, `Tooltip`, `ProgressRing`, `IndeterminateBar`, `Skeleton`, `CountUp`.
- Pantalla → `Screen`. Detalle (`#/x/<id>`) → `DetailView` + `DetailSection` + `Fact`. No reproduzcas su cabecera a mano.
- **Foco**: el anillo es global (`:focus-visible`). No pongas `focus-visible:outline-*`; si se recorta en una fila, `focus-visible:-outline-offset-2`.
- **Ventana mínima 1100 × 720**: una tabla no puede desbordar. En las rejillas, columnas `minmax(mínimo, …fr)` cuya suma de mínimos y huecos quede por debajo de 985 px, y `min-w-0 truncate` en las celdas.
- Iconos `lucide-react`: 11–13 en metadatos, 14–16 en botones y filas, 18–22 en cabeceras; decorativos con `aria-hidden`.
- Carga → `Skeleton` del tamaño final. Si la vista depende de dos consultas, espera a las dos: pintar con una y recolocar con la otra hace volar las tarjetas.

## Animación

Cada animación responde a una pregunta del usuario (¿funciona?, ¿cuánto falta?, ¿qué ha cambiado?). Si no, sobra.

**Con Motion** (entradas, salidas, reordenar):

```tsx
const { reduced } = useMotionPreference();
<motion.div
  initial={{ opacity: 0, y: reduced ? 0 : 8 }}
  animate={{ opacity: 1, y: 0 }}
  exit={{ opacity: 0 }}
  transition={reduced ? reducedPreset : smooth}
/>
```

| Preset | Para |
|---|---|
| `instant` | pulsación, foco |
| `quick` | menús, tooltips, chips, mensajes de campo |
| `smooth` | paneles, cambio de vista, entrada de listas (con `stagger`) |
| `spring.snappy` | indicadores que se deslizan, reordenar |
| `spring.soft` | nodos, diálogos, panel lateral |
| `draw` · `celebrate` · `alarm` | aparición de líneas · éxito · error (una sola vez) |

**Con CSS** (hover, color, giros):

- `transition-colors` a secas ya usa `quick`. Para otra cosa: `duration-instant | quick | smooth | crossfade | draw`. Nunca `duration-150` ni `400ms`; en `style`, `var(--motion-crossfade)`.
- Mover algo al pasar el ratón: `full-motion:hover:scale-110`. No uses `motion-safe:`, que ignora el ajuste de la app.

**Bucles**: solo clases CSS de `loops.css` (`loop-spin`, `loop-ambient`, `loop-warn`, `loop-shimmer`…). Nunca `animate-spin` ni `repeat: Infinity`: no se paran con la ventana oculta. Un bucle nuevo se añade a los tres sitios de `loops.css`: su clase, la regla de `data-motion='reduced'` y la de `data-hidden`. Lo dibujado en canvas usa `subscribeFrame`.

**Qué se anima**: `transform`, `opacity`, `stroke-dashoffset`, `pathLength` y el color. No `height`, `width`, `top` ni `left`: para que algo aparezca, `opacity` + `y`; para que los vecinos se recoloquen, `layout="position"`; una barra de progreso, `scaleX` con `origin-left` y `progressSpring`.

## Textos en cada sistema

Arka corre en macOS, Windows y Linux. Los textos se escriben **una vez, en la forma de macOS**, y `ui/src/lib/platform.ts` los adapta al arrancar, en todos los espacios de i18n:

| Se escribe | Windows | Linux |
|---|---|---|
| este Mac · this Mac | este equipo · this PC | este equipo · this computer |
| llavero · keychain | Administrador de credenciales · Credential Manager | llavero · keyring |
| en Finder · in Finder | en el Explorador · in File Explorer | en el gestor de ficheros · in the file manager |
| la barra de menús | el área de notificación | la bandeja del sistema |
| `⌘K`, `⌘⇧N`, `⌘⏎` | `Ctrl+K`… | `Ctrl+K`… |
| `/Users/ana/…` | `C:\Users\ana\…` | `/home/ana/…` |

- Usa esas formas tal cual, o directamente «este equipo», que vale en los tres.
- Un literal fuera de i18n (un atajo en un `Kbd`, una ruta de ejemplo) pasa por `platformWording('⌘K')`.
- Lo que ninguna regla puede adaptar (cómo se instala una herramienta, dónde están los logs) va entero en `platform.windows` y `platform.linux` de los dos idiomas y se apunta en `PLATFORM_TEXTS`.
- Un texto que genera Rust usa `format::THIS_COMPUTER` y `format::SECRET_STORE`; nunca «Este Mac» a mano.
- Los nombres de modelo (Mac mini, MacBook, iMac) no se tocan.

`platform.test.ts` recorre todos los textos en los dos idiomas y falla si en Windows o Linux queda algo de macOS. Para verlo en el navegador: `?platform=windows` o `?platform=linux`.

## Antes de darlo por hecho

1. `pnpm lint && pnpm typecheck && pnpm test` desde `ui/` (incluye `theme.test.ts`).
2. Míralo de verdad (`pnpm dev`, con datos simulados) en **oscuro y claro**, a **1440 × 900 y 1100 × 720**, y con **movimiento reducido** (Ajustes → Apariencia).
3. Comprueba el foco con Tab y que ningún texto se corta ni se solapa.
4. Token, preset o bucle nuevo: actualiza en el mismo cambio este fichero y el SDD §14.5 o §14.6.
