/**
 * Live preview of the appearance (SDD §14.4): the line of the server in three states —
 * Copiando (vivid, glow and particles), Al día (base with the heartbeat) and Aviso (muted with
 * the ⚠ badge) — drawn with the same strokes and badges as the schematic.
 */
import { Monitor, type LucideIcon } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { IdentityAvatar } from '@/design-system/IdentityAvatar';
import type { IdentityTones } from '@/design-system/identity';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { LineState } from '@/lib/contracts';
import { LineBadge } from '@/features/schematic/components/edges/LineBadge';
import { LineStroke } from '@/features/schematic/components/edges/LineStroke';
import { lineVisual } from '@/features/schematic/model/lineStates';

const STATES: readonly LineState[] = ['copying', 'healthy', 'warning'];
const W = 272;
const H = 30;
const PATH = `M 4 ${H / 2} C ${W * 0.4} ${H / 2 - 9}, ${W * 0.6} ${H / 2 + 9}, ${W - 4} ${H / 2}`;

export function LinePreview({ tones, icon, imageSrc }: { tones: IdentityTones; icon: LucideIcon; imageSrc?: string | undefined }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  return (
    <figure aria-label={t('appearance.previewAria')} className="flex flex-col gap-2.5 rounded-lg border border-border-1 bg-bg-0/60 p-3.5" data-line-preview="">
      <figcaption className="text-xs font-medium text-fg-2">{t('appearance.preview')}</figcaption>
      {STATES.map((state) => {
        const badge = lineVisual(state).badge;
        return (
          <div key={state} className="flex items-center gap-2" data-preview-state={state}>
            <IdentityAvatar tones={tones} icon={icon} imageSrc={imageSrc} size={24} badge={state === 'warning' ? 'warning' : null} />
            <div className="relative" style={{ width: W, height: H }}>
              <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`} aria-hidden className="overflow-visible">
                <LineStroke id={`preview-${state}`} state={state} path={PATH} tones={tones} reduced={reduced} particles={state === 'copying' && !reduced} />
                {state === 'copying' && !reduced && <Particles color={tones.vivid} glow={tones.glow} />}
              </svg>
              {badge && <LineBadge kind={badge} x={W / 2} y={H / 2} dimmed={false} reduced={reduced} tones={tones} />}
            </div>
            <span className="grid size-6 shrink-0 place-items-center rounded-md border border-border-2 text-fg-3" aria-hidden>
              <Monitor size={13} />
            </span>
            <span className="min-w-0 flex-1 truncate text-xs text-fg-2">{t(`lineState.${state}`)}</span>
          </div>
        );
      })}
    </figure>
  );
}

/** A few particles travelling the preview path (SVG `animateMotion`, never with reduced motion). */
function Particles({ color, glow }: { color: string; glow: string }) {
  return (
    <>
      {[0, 0.45, 0.9, 1.35].map((begin) => (
        <g key={begin}>
          <circle r={5} fill={glow}>
            <animateMotion dur="1.8s" begin={`-${begin}s`} repeatCount="indefinite" path={PATH} />
          </circle>
          <circle r={2.1} fill={color}>
            <animateMotion dur="1.8s" begin={`-${begin}s`} repeatCount="indefinite" path={PATH} />
          </circle>
        </g>
      ))}
    </>
  );
}
