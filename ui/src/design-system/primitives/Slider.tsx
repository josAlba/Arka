/** Range slider (native input, themed in index.css `.arka-range`) with end labels. */
import type { ReactNode } from 'react';
import { cx } from '../cx';

export interface SliderProps {
  id?: string;
  value: number;
  onChange: (value: number) => void;
  min: number;
  max: number;
  step?: number;
  label: string;
  valueText?: string;
  startLabel?: ReactNode;
  endLabel?: ReactNode;
  describedBy?: string | undefined;
  className?: string;
}

export function Slider({ id, value, onChange, min, max, step = 1, label, valueText, startLabel, endLabel, describedBy, className }: SliderProps) {
  const fill = ((value - min) / Math.max(1, max - min)) * 100;
  return (
    <div className={cx('flex flex-col gap-2', className)}>
      <input
        id={id}
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        aria-label={label}
        aria-valuetext={valueText}
        aria-describedby={describedBy}
        onChange={(e) => onChange(Number(e.target.value))}
        className="arka-range w-full"
        style={{ '--fill': `${fill}%` } as React.CSSProperties /* custom property for the track fill */}
      />
      {(startLabel || endLabel) && (
        <div className="flex justify-between text-xs text-fg-3">
          <span>{startLabel}</span>
          <span>{endLabel}</span>
        </div>
      )}
    </div>
  );
}
