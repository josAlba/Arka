/**
 * Layout of the detail views (a task `#/tasks/<id>`, a server `#/servers/<id>`), so they read
 * as one system: "← Volver" on top, a header with the identity, the title, the facts and the
 * actions, then a grid of sections. Also the back affordance of the screens without a nav tab
 * (Ajustes, Notificaciones): `BackButton` + `useEscapeBack`.
 */
import { ArrowLeft } from 'lucide-react';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { goBack, type Route } from '@/app/router';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useEscapeBack } from './useEscapeBack';

/** "← Volver": the previous screen, or `fallback` when the user landed here directly. */
export function BackButton({ fallback = 'schematic', label, className }: { fallback?: Route; label?: string; className?: string }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const text = label ?? t('nav.back');
  const aria = label ? t('nav.backTo', { label }) : t('nav.back');
  return (
    <motion.button
      type="button"
      onClick={() => goBack(fallback)}
      aria-label={aria}
      whileHover={reduced ? {} : { x: -2 }}
      transition={reduced ? reducedPreset : quick}
      className={cx(
        'inline-flex h-7 items-center gap-1.5 rounded-sm pr-2 pl-1 text-sm font-medium text-fg-2 transition-colors duration-150 hover:bg-hover hover:text-fg-1 focus-visible:outline-2 focus-visible:outline-accent',
        className,
      )}
      data-testid="back-button"
    >
      <ArrowLeft size={15} aria-hidden />
      {text}
    </motion.button>
  );
}

export interface DetailViewProps {
  /** Where "Volver" lands when there is nothing behind (the list the view belongs to). */
  fallback: Route;
  /** Name of that list ("Tareas", "Servidores"), shown as "← Tareas". */
  backLabel: string;
  leading?: ReactNode;
  title: ReactNode;
  /** One line under the title (server, host, path). */
  subtitle?: ReactNode;
  /** State badges and live progress, right of the title. */
  status?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  testId?: string;
}

export function DetailView({ fallback, backLabel, leading, title, subtitle, status, actions, children, testId }: DetailViewProps) {
  useEscapeBack(fallback);
  return (
    <div className="flex h-full flex-col" data-testid={testId}>
      <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain" style={{ scrollPaddingBottom: 'calc(var(--dock-h, 0px) + 16px)' }}>
        <div className="mx-auto w-full max-w-[1320px] px-8 pt-5" style={{ paddingBottom: 'calc(var(--dock-h, 0px) + 32px)' }}>
          <BackButton fallback={fallback} label={backLabel} className="-ml-1" />
          <header className="mt-3 flex flex-wrap items-start gap-x-6 gap-y-4 pb-6">
            <div className="flex min-w-0 flex-1 items-start gap-4">
              {leading}
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
                  <h1 className="min-w-0 truncate text-[28px] leading-tight font-semibold tracking-[-0.03em] text-fg-1">{title}</h1>
                  {status}
                </div>
                {subtitle && <div className="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-fg-2">{subtitle}</div>}
              </div>
            </div>
            {actions && <div className="flex shrink-0 flex-wrap items-center gap-2">{actions}</div>}
          </header>
          <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-2">{children}</div>
        </div>
      </div>
    </div>
  );
}

/** A card of a detail view. `wide` spans both columns. */
export function DetailSection({
  title,
  index,
  aside,
  wide,
  children,
  testId,
}: {
  title: string;
  index: number;
  aside?: ReactNode;
  wide?: boolean;
  children: ReactNode;
  testId?: string;
}) {
  const { reduced } = useMotionPreference();
  return (
    <motion.section
      aria-label={title}
      data-testid={testId}
      initial={{ opacity: 0, y: reduced ? 0 : 8 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(index, stagger.listMax) * stagger.list }}
      className={cx('min-w-0 rounded-lg border border-border-1 bg-bg-1/60 px-5 py-4', wide && 'lg:col-span-2')}
    >
      <div className="mb-3 flex items-baseline justify-between gap-3">
        <h2 className="text-sm font-semibold text-fg-1">{title}</h2>
        {aside}
      </div>
      {children}
    </motion.section>
  );
}

/** A label / value pair of a section. */
export function Fact({ label, children, className }: { label: string; children: ReactNode; className?: string }) {
  return (
    <div className={cx('min-w-0', className)}>
      <dt className="text-xs text-fg-3">{label}</dt>
      <dd className="mt-0.5 min-w-0 text-sm text-fg-1">{children}</dd>
    </div>
  );
}

/** A row of a list inside a section that opens something (a run, a version, a task). */
export function DetailRow({ onOpen, label, children, testId, action }: { onOpen: () => void; label: string; children: ReactNode; testId?: string; /** A control of its own, next to the row (never inside its button). */ action?: ReactNode }) {
  return (
    <li className="flex min-w-0 items-center gap-2">
      <button
        type="button"
        onClick={onOpen}
        aria-label={label}
        data-testid={testId}
        className="flex min-w-0 flex-1 items-center gap-3 rounded-sm px-2 py-1.5 text-left text-sm transition-colors duration-150 hover:bg-hover focus-visible:outline-2 focus-visible:outline-accent"
      >
        {children}
      </button>
      {action}
    </li>
  );
}
