import { useId } from 'react';
import type { MacModel } from '@/lib/contracts';
import { MacSilhouette } from './MacSilhouette';

/** Keep the detected machine recognisable, even at semantic zoom. */
export function HubDevice({ model, active, width }: { model: MacModel; active: boolean; width: number }) {
  const lid = useId();
  return (
    <svg aria-hidden className="hub-device" width={width} height={width * 0.62} viewBox="0 0 200 124" fill="none">
      <g stroke="currentColor" strokeWidth="0.75" opacity={active ? 1 : 0.45} className="transition-opacity">
        <ellipse cx="100" cy="79" rx="98" ry="43" strokeDasharray="3 5" opacity=".55" />
        <ellipse cx="100" cy="79" rx="85" ry="37" />
        <ellipse cx="100" cy="79" rx="73" ry="31" strokeWidth="0.8" strokeDasharray="64 6 6 6" />
        {active && <path d="M37 78 100 48 163 78 100 109Z" strokeWidth="1.5" />}
      </g>
      <g transform="translate(14 6) scale(.86)">
      <g className="machine">
        {model === 'mac-mini' ? (
          <>
            <defs>
              <linearGradient id={lid} x2=".8" y2="1">
                <stop stopColor="var(--device-top)" />
                <stop offset="1" stopColor="var(--device-edge)" />
              </linearGradient>
            </defs>
            <path d="M40 43V64Q40 69 47 72L91 94Q100 98 109 94L153 72Q160 69 160 64V43Z" fill="var(--device-side)" stroke="var(--device-edge)" strokeWidth="1" />
            <path d="M45 37 91 14Q100 10 109 14L155 37Q166 43 155 49L109 72Q100 76 91 72L45 49Q34 43 45 37Z" fill={`url(#${lid})`} stroke="var(--fg-2)" />
            <path d="M83 45H117L110 52H90ZM98 32V42H86ZM101 30 115 42H101Z" fill="var(--device-side)" />
            <path d="M50 61l9 5m5 2 9 5" stroke="var(--fg-2)" strokeWidth="3" strokeLinecap="round" />
            <circle cx="87" cy="80" r="3" fill={active ? 'currentColor' : 'var(--fg-3)'} />
          </>
        ) : (
          <g transform="translate(24 4)">
            <MacSilhouette model={model} active={active} width={152} />
          </g>
        )}
      </g>
      </g>
    </svg>
  );
}
