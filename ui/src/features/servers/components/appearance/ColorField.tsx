/**
 * Colour of a server or group (SDD §14.4 "Apariencia"): "inherit", the 12 tones of the
 * identity palette and a colour wheel for a free hue. The reserved reds and ambers are drawn
 * faded on the wheel; a hue picked there shifts to the nearest allowed one, and the field
 * says so.
 */
import { Check, Link2, TriangleAlert } from 'lucide-react';
import { useId, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { PALETTE, identityTones, isReservedHue, shiftHue, type ThemeName } from '@/design-system/identity';
import { useTheme } from '@/design-system/useTheme';
import type { IdentityColor } from '@/lib/contracts';
import { angleOf } from '../../model/wheel';

export interface ColorFieldProps {
  value: IdentityColor | null;
  onChange: (color: IdentityColor | null) => void;
  /** What "inherit" resolves to: the group name and colour, or the app accent. */
  inherited: { hue: number; label: string };
  /** Centre of the wheel (the live avatar). */
  children?: React.ReactNode;
  /** Below the palette (the live preview of the line). */
  preview?: React.ReactNode;
}

export function ColorField({ value, onChange, inherited, children, preview }: ColorFieldProps) {
  const { t } = useTranslation();
  const { theme } = useTheme();
  const [shiftedFrom, setShiftedFrom] = useState<number | null>(null);
  const hue = value ? (value.kind === 'palette' ? (PALETTE.find((p) => p.color === value.color)?.hue ?? inherited.hue) : value.hue) : inherited.hue;
  const pickHue = (raw: number) => {
    const s = shiftHue(raw);
    setShiftedFrom(s.shifted ? Math.round(raw) % 360 : null);
    onChange({ kind: 'custom', hue: s.hue });
  };
  const pick = (color: IdentityColor | null) => {
    setShiftedFrom(null);
    onChange(color);
  };
  const options: (IdentityColor | null)[] = [null, ...PALETTE.map((p) => ({ kind: 'palette' as const, color: p.color }))];
  const selectedIndex = !value ? 0 : value.kind === 'palette' ? options.findIndex((o) => o?.kind === 'palette' && o.color === value.color) : -1;

  const onSwatchKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const step = e.key === 'ArrowRight' || e.key === 'ArrowDown' ? 1 : e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 0;
    if (step === 0) return;
    e.preventDefault();
    const next = (Math.max(0, selectedIndex) + step + options.length) % options.length;
    pick(options[next] ?? null);
    e.currentTarget.querySelectorAll<HTMLElement>('[role="radio"]')[next]?.focus();
  };

  return (
    <div className="flex items-start gap-5">
      <HueWheel hue={hue} custom={value?.kind === 'custom'} theme={theme} onPick={pickHue} label={t('appearance.wheelAria')}>
        {children}
      </HueWheel>
      <div className="flex min-w-0 flex-1 flex-col gap-2.5">
        <span className="text-xs font-medium text-fg-2">{t('appearance.palette')}</span>
        <div role="radiogroup" aria-label={t('appearance.palette')} className="grid grid-cols-[repeat(7,28px)] gap-2" onKeyDown={onSwatchKey}>
          {options.map((o, i) => {
            const selected = i === selectedIndex;
            const swatchHue = o ? (PALETTE.find((p) => o.kind === 'palette' && p.color === o.color)?.hue ?? inherited.hue) : inherited.hue;
            const tones = identityTones(swatchHue, theme);
            const name = o?.kind === 'palette' ? t(`appearance.colors.${o.color}`) : inherited.label;
            return (
              <button
                key={o?.kind === 'palette' ? o.color : 'inherit'}
                type="button"
                role="radio"
                aria-checked={selected}
                aria-label={name}
                title={name}
                tabIndex={selected || (selectedIndex < 0 && i === 0) ? 0 : -1}
                onClick={() => pick(o)}
                className="grid size-7 place-items-center rounded-full outline-offset-2 transition-transform full-motion:hover:scale-110"
                style={{
                  background: o ? tones.base : `repeating-linear-gradient(135deg, ${tones.tint} 0 4px, transparent 4px 7px)`,
                  boxShadow: selected
                    ? `0 0 0 2px var(--bg-1), 0 0 0 4px ${tones.base}`
                    : o
                      ? undefined
                      : `inset 0 0 0 1.5px ${tones.base}`,
                }}
              >
                {selected ? (
                  <Check size={14} strokeWidth={3} color={o ? tones.ink : tones.base} aria-hidden />
                ) : (
                  !o && <Link2 size={12} strokeWidth={2.4} color={tones.base} aria-hidden />
                )}
              </button>
            );
          })}
        </div>
        <p className="text-xs text-fg-3">
          {value === null
            ? inherited.label
            : value.kind === 'custom'
              ? t('appearance.hue', { hue: value.hue })
              : t(`appearance.colors.${value.color}`)}
        </p>
        {shiftedFrom !== null && value?.kind === 'custom' && (
          <p role="status" className="flex items-start gap-1.5 text-xs leading-relaxed text-warn">
            <TriangleAlert size={13} className="mt-0.5 shrink-0" aria-hidden />
            {t('appearance.shifted', { hue: value.hue })}
          </p>
        )}
        {preview}
      </div>
    </div>
  );
}

const SIZE = 156;
const R_OUT = SIZE / 2 - 2;
const R_IN = R_OUT - 16;

function polar(r: number, deg: number): [number, number] {
  const rad = (deg * Math.PI) / 180;
  return [SIZE / 2 + r * Math.sin(rad), SIZE / 2 - r * Math.cos(rad)];
}

function segment(from: number, to: number): string {
  const [x1, y1] = polar(R_OUT, from);
  const [x2, y2] = polar(R_OUT, to);
  const [x3, y3] = polar(R_IN, to);
  const [x4, y4] = polar(R_IN, from);
  return `M${x1} ${y1} A${R_OUT} ${R_OUT} 0 0 1 ${x2} ${y2} L${x3} ${y3} A${R_IN} ${R_IN} 0 0 0 ${x4} ${y4} Z`;
}

const STEP = 6;

function HueWheel({
  hue,
  custom,
  theme,
  onPick,
  label,
  children,
}: {
  hue: number;
  custom: boolean;
  theme: ThemeName;
  onPick: (hue: number) => void;
  label: string;
  children?: React.ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const hatch = useId();
  const [dragging, setDragging] = useState(false);
  const fromPointer = (e: PointerEvent<HTMLDivElement>) => {
    const box = ref.current?.getBoundingClientRect();
    if (!box) return;
    onPick(angleOf(e.clientX - box.left - box.width / 2, e.clientY - box.top - box.height / 2));
  };
  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const big = e.shiftKey ? 10 : 1;
    const delta =
      e.key === 'ArrowRight' || e.key === 'ArrowUp' ? big : e.key === 'ArrowLeft' || e.key === 'ArrowDown' ? -big : e.key === 'PageUp' ? 30 : e.key === 'PageDown' ? -30 : 0;
    if (delta === 0) return;
    e.preventDefault();
    // Jump over the reserved arc in the direction of travel.
    let next = (hue + delta + 360) % 360;
    if (isReservedHue(next)) next = delta > 0 ? 110 : 349;
    onPick(next);
  };
  const [kx, ky] = polar((R_OUT + R_IN) / 2, hue);
  const knob = identityTones(hue, theme);
  return (
    <div
      ref={ref}
      role="slider"
      tabIndex={0}
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={359}
      aria-valuenow={hue}
      aria-valuetext={`${hue}°`}
      onKeyDown={onKey}
      onPointerDown={(e) => {
        const box = ref.current?.getBoundingClientRect();
        if (!box) return;
        const dx = e.clientX - box.left - box.width / 2;
        const dy = e.clientY - box.top - box.height / 2;
        // Only the ring picks; the centre is the preview.
        if (Math.hypot(dx, dy) < R_IN - 6) return;
        setDragging(true);
        e.currentTarget.setPointerCapture(e.pointerId);
        fromPointer(e);
      }}
      onPointerMove={(e) => dragging && fromPointer(e)}
      onPointerUp={() => setDragging(false)}
      onPointerCancel={() => setDragging(false)}
      className="relative shrink-0 cursor-crosshair touch-none rounded-full outline-offset-4"
      style={{ width: SIZE, height: SIZE }}
      data-hue-wheel=""
    >
      <svg width={SIZE} height={SIZE} viewBox={`0 0 ${SIZE} ${SIZE}`} aria-hidden>
        <defs>
          <pattern id={hatch} width="5" height="5" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
            <rect width="5" height="5" fill="var(--bg-1)" />
            <line x1="0" y1="0" x2="0" y2="5" stroke="var(--fg-3)" strokeWidth="1.2" opacity="0.5" />
          </pattern>
        </defs>
        {Array.from({ length: 360 / STEP }, (_, i) => {
          const from = i * STEP;
          const mid = from + STEP / 2;
          const reserved = isReservedHue(mid);
          return (
            <path
              key={from}
              d={segment(from, from + STEP + 0.6)}
              fill={reserved ? `url(#${hatch})` : identityTones(mid, theme).base}
              opacity={reserved ? 0.7 : 1}
            />
          );
        })}
      </svg>
      <span
        aria-hidden
        className="pointer-events-none absolute rounded-full"
        style={{
          width: custom ? 22 : 16,
          height: custom ? 22 : 16,
          left: 0,
          top: 0,
          transform: `translate(${kx}px, ${ky}px) translate(-50%, -50%)`,
          background: knob.base,
          boxShadow: `0 0 0 3px var(--bg-1), 0 0 0 4.5px ${custom ? 'var(--fg-1)' : knob.base}, var(--shadow-node)`,
          transition: dragging ? undefined : 'transform var(--motion-quick) var(--ease-standard)',
        }}
      />
      <div className={cx('pointer-events-none absolute inset-0 grid place-items-center')}>{children}</div>
    </div>
  );
}
