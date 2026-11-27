/**
 * A 10-minute sparkline drawn on a canvas (SDD §14.8: never one SVG node per point).
 * It redraws on a `requestAnimationFrame` when its samples change.
 */
import { useEffect, useRef } from 'react';

export interface SparklineProps {
  values: readonly number[];
  /** Upper bound of the scale (e.g. 100 for CPU %); default the max of the values. */
  max?: number;
  width: number;
  height: number;
  /** CSS colour (a token). */
  color?: string;
  label: string;
  className?: string;
}

export function Sparkline({ values, max, width, height, color = 'var(--line-active)', label, className }: SparklineProps) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = ref.current;
    if (!canvas) return;
    const frame = requestAnimationFrame(() => {
      const ctx = canvas.getContext('2d');
      if (!ctx) return;
      const dpr = globalThis.devicePixelRatio || 1;
      canvas.width = Math.round(width * dpr);
      canvas.height = Math.round(height * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, width, height);
      if (values.length < 2) return;
      const resolved = getComputedStyle(canvas).getPropertyValue('--spark').trim() || color;
      const top = Math.max(max ?? 0, ...values, 1e-9);
      const step = width / Math.max(1, values.length - 1);
      const y = (v: number) => height - 1 - (Math.min(v, top) / top) * (height - 2);
      ctx.beginPath();
      values.forEach((v, i) => (i === 0 ? ctx.moveTo(0, y(v)) : ctx.lineTo(i * step, y(v))));
      ctx.lineWidth = 1.25;
      ctx.strokeStyle = resolved;
      ctx.lineJoin = 'round';
      ctx.stroke();
      ctx.lineTo(width, height);
      ctx.lineTo(0, height);
      ctx.closePath();
      ctx.globalAlpha = 0.14;
      ctx.fillStyle = resolved;
      ctx.fill();
      ctx.globalAlpha = 1;
    });
    return () => cancelAnimationFrame(frame);
  }, [values, max, width, height, color]);
  return (
    <canvas
      ref={ref}
      role="img"
      aria-label={label}
      className={className}
      style={{ width, height, ['--spark' as string]: color }}
    />
  );
}
