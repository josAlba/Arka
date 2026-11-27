/**
 * Line-art silhouettes of the detected computer (SDD §14.5 "Iconos"): the Mac
 * model, or a generic PC (a display and a tower) on Windows. Drawn like the
 * rest of the icons (rounded strokes, no fills beyond a matte body), with a
 * status light that turns green while copies run. Tokens only.
 */
import type { MacModel } from '@/lib/contracts';

interface Props {
  model: MacModel;
  /** Status light on (copies running). */
  active: boolean;
  width?: number;
}

const BODY = 'var(--mac-body)';
const EDGE = 'var(--mac-edge)';
const DETAIL = 'var(--fg-3)';
const SCREEN = 'var(--bg-0)';
/** Stroke in viewBox units (≈ 1.4 px at the node size, like lucide at 24 px). */
const SW = 2;

const line = { stroke: EDGE, strokeWidth: SW, strokeLinecap: 'round', strokeLinejoin: 'round' } as const;
const detail = { stroke: DETAIL, strokeWidth: 1.4, strokeLinecap: 'round', strokeLinejoin: 'round', fill: 'none' } as const;

export function MacSilhouette({ model, active, width = 128 }: Props) {
  const led = active ? 'var(--line-active)' : DETAIL;
  return (
    <svg width={width} height={(width * 72) / 128} viewBox="0 0 128 72" fill="none" aria-hidden>
      <ellipse cx="64" cy="67" rx="48" ry="3" fill={SCREEN} opacity="0.55" />
      <Body model={model} />
      {model === 'macbook' ? (
        // A laptop has no status light: copies show as a thin activity bar on the display.
        active && <rect x="52" y="43" width="24" height="1.8" rx="0.9" fill="var(--line-active)" />
      ) : (
        <>
          {active && <circle cx={LED[model].x} cy={LED[model].y} r="4.5" fill="var(--line-active)" opacity="0.22" />}
          <circle cx={LED[model].x} cy={LED[model].y} r={LED[model].r} fill={led} />
        </>
      )}
    </svg>
  );
}

const LED: Record<MacModel, { x: number; y: number; r: number }> = {
  'mac-mini': { x: 99, y: 52.5, r: 1.4 },
  'mac-studio': { x: 99, y: 50, r: 1.5 },
  macbook: { x: 64, y: 51.2, r: 0.9 },
  imac: { x: 64, y: 50.5, r: 1.1 },
  'mac-pro': { x: 80, y: 57.5, r: 1.3 },
  // Power light at the top of the tower's front.
  'windows-pc': { x: 101, y: 19, r: 1.3 },
  other: { x: 64, y: 47.5, r: 1 },
};

/** Rounded box seen from slightly above: a top face and a front face. */
function Box({ top, front, bottom }: { top: number; front: number; bottom: number }) {
  // Top face (a shallow trapezoid) and the front panel share the edge at `front`.
  const topFace = `M31 ${top} H97 Q101.5 ${top} 103.5 ${top + 3} L108 ${front - 1.5} Q108.6 ${front} 106.5 ${front} H21.5 Q19.4 ${front} 20 ${front - 1.5} L24.5 ${top + 3} Q26.5 ${top} 31 ${top} Z`;
  const frontFace = `M20 ${front} H108 V${bottom - 6} Q108 ${bottom} 102 ${bottom} H26 Q20 ${bottom} 20 ${bottom - 6} Z`;
  return (
    <>
      <path d={frontFace} fill={BODY} {...line} />
      <path d={topFace} fill={BODY} {...line} />
      <path d={topFace} fill="var(--fg-1)" opacity="0.07" />
    </>
  );
}

function Body({ model }: { model: MacModel }) {
  switch (model) {
    case 'mac-mini':
      return (
        <>
          <Box top={34} front={44} bottom={61} />
          {/* Front: two USB-C, headphone jack; status light on the right. */}
          <rect x="29" y="51.3" width="7" height="2.4" rx="1.2" {...detail} />
          <rect x="39" y="51.3" width="7" height="2.4" rx="1.2" {...detail} />
          <circle cx="51" cy="52.5" r="1.3" {...detail} />
        </>
      );
    case 'mac-studio':
      return (
        <>
          <Box top={20} front={30} bottom={61} />
          <rect x="29" y="48.8" width="7" height="2.4" rx="1.2" {...detail} />
          <rect x="39" y="48.8" width="7" height="2.4" rx="1.2" {...detail} />
          <rect x="52" y="48.6" width="14" height="2.8" rx="1" {...detail} />
          {/* Vents along the bottom edge. */}
          <path d="M34 58.5 H94" {...detail} strokeDasharray="1.2 2.2" opacity="0.7" />
        </>
      );
    case 'macbook':
      return (
        <>
          {/* Lid with display and notch. */}
          <rect x="27" y="5" width="74" height="49" rx="4" fill={BODY} {...line} />
          <rect x="31" y="9" width="66" height="39" rx="1.5" fill={SCREEN} opacity="0.75" />
          <rect x="58.5" y="9" width="11" height="2.6" rx="1.3" fill={BODY} />
          {/* Base, seen edge-on, with the thumb notch. */}
          <path d="M13 55 H115 L112 60.5 Q111 62 108.5 62 H19.5 Q17 62 16 60.5 Z" fill={BODY} {...line} />
          <path d="M55 55 V55.6 Q55 57 56.4 57 H71.6 Q73 57 73 55.6 V55" {...detail} />
        </>
      );
    case 'imac':
      return (
        <>
          <path d="M54 56 L51.5 63.5 H76.5 L74 56" fill={BODY} {...line} />
          <path d="M45 64 H83" {...line} />
          <rect x="20" y="3" width="88" height="54" rx="4" fill={BODY} {...line} />
          <rect x="24" y="7" width="80" height="38" rx="1.5" fill={SCREEN} opacity="0.75" />
          {/* The chin. */}
          <path d="M20.5 45 H107.5" {...detail} opacity="0.6" />
        </>
      );
    case 'mac-pro':
      return (
        <>
          {/* Handles above the tower. */}
          <path d="M49 9 V5 Q49 2 52 2 H57" {...line} />
          <path d="M79 9 V5 Q79 2 76 2 H71" {...line} />
          <rect x="42" y="8" width="44" height="54" rx="4.5" fill={BODY} {...line} />
          {Array.from({ length: 5 }, (_, r) =>
            Array.from({ length: 4 }, (_, c) => (
              <circle key={`${r}-${c}`} cx={52.5 + c * 7.7} cy={17 + r * 8} r="2.4" {...detail} />
            )),
          )}
          <path d="M46 62 V64.5 M82 62 V64.5" {...line} />
        </>
      );
    case 'windows-pc':
      return (
        <>
          {/* Display on a stand, to the left. */}
          <path d="M43 47 V56 M51 47 V56 M37 57.5 H57" {...line} />
          <rect x="10" y="9" width="74" height="39" rx="3" fill={BODY} {...line} />
          <rect x="14" y="13" width="66" height="30" rx="1.2" fill={SCREEN} opacity="0.75" />
          {/* Tower, to the right: power light, drive slot and vents. */}
          <rect x="91" y="12" width="20" height="49" rx="3" fill={BODY} {...line} />
          <path d="M95.5 27 H106.5" {...detail} />
          <path d="M95.5 49 H106.5 M95.5 52.5 H106.5 M95.5 56 H106.5" {...detail} opacity="0.7" />
        </>
      );
    default:
      // Generic Mac: a display on a stand.
      return (
        <>
          <path d="M59 51 V61 M69 51 V61 M50 62 H78" {...line} />
          <rect x="26" y="6" width="76" height="46" rx="3.5" fill={BODY} {...line} />
          <rect x="30" y="10" width="68" height="34" rx="1.5" fill={SCREEN} opacity="0.75" />
        </>
      );
  }
}
