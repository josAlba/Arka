/**
 * "Espacio" in the server panel (SDD §14.3, §10.9, a slot of `ServerPanel`): a bar per
 * measured path (used and free, with the warning threshold marked), the date of the measure,
 * "Comprobar ahora" and, when a path cannot be measured, why.
 */
import { AlertTriangle, CheckCircle2, CircleSlash, HardDrive, XCircle } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth, stateCrossfade } from '@/design-system/motion';
import { Button } from '@/design-system/primitives';
import { TONE_COLOR, TONE_TEXT, type Tone } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { ServerPanelSection, type ServerPanelSlotProps } from '@/features/schematic/components/panel/server/slotKit';
import type { LowSpacePolicyDto, SpaceLevel, SpacePathDto } from '@/lib/contracts-alerts';
import { errorCode } from '@/lib/errors';
import { formatBytes, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useCheckSpaceNow, useSpaceSubject } from '@/lib/ipc-alerts';
import { useToasts } from '@/shell/toasts';
import { permilleText, thresholdMark, usedFraction } from '@/lib/space';
import { checkErrorKey } from '../model/filters';

const LEVEL_TONE: Record<SpaceLevel, Tone> = { unknown: 'off', ok: 'ok', low: 'warn', critical: 'err' };
const REASONS = ['databaseOnly', 'noFileAccess', 'sftpNotReported', 'ftpNotReported', 'objectStorage', 'webDavNotReported', 'disconnected'] as const;
const LEVEL_ICON = { unknown: CircleSlash, ok: CheckCircle2, low: AlertTriangle, critical: XCircle } as const;

export function SpacePathBar({ path, policy }: { path: SpacePathDto; policy: LowSpacePolicyDto }) {
  const { t } = useTranslation('alerts');
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const used = usedFraction(path);
  const mark = thresholdMark(policy, path.total);
  const tone = LEVEL_TONE[path.level];
  const Icon = LEVEL_ICON[path.level];
  const shown = path.path === '~' ? t('space.home') : path.path;
  const levelText = t(`space.level.${path.level}`);
  const sizes =
    path.free !== undefined
      ? path.total !== undefined
        ? t('space.free', { free: formatBytes(path.free, locale), total: formatBytes(path.total, locale) })
        : t('space.freeOnly', { free: formatBytes(path.free, locale) })
      : null;
  const unavailable = path.unavailable
    ? path.unavailable.code === 'failed'
      ? t('space.unavailable.failed', { message: path.unavailable.message ?? '' })
      : (() => {
          const code = REASONS.find((r) => r === path.unavailable?.code);
          return code ? t(`space.unavailable.${code}`) : (path.unavailable.message ?? path.unavailable.code);
        })()
    : null;
  return (
    <li className="flex flex-col gap-1.5" data-testid={`space-path-${path.path}`} data-level={path.level}>
      <div className="flex items-baseline justify-between gap-2">
        <span className="num min-w-0 truncate text-sm text-fg-1" title={path.path}>
          {shown}
        </span>
        <span className="flex shrink-0 items-center gap-1 text-xs" style={{ color: TONE_TEXT[tone] }}>
          <Icon size={12} aria-hidden />
          {path.freePermille !== undefined ? t('space.percentFree', { percent: permilleText(path.freePermille, locale) }) : levelText}
        </span>
      </div>
      {used !== undefined && (
        <div
          className="relative h-2 overflow-hidden rounded-full bg-[var(--surface-hover)]"
          role="img"
          aria-label={t('space.usedAria', {
            path: shown,
            used: formatBytes((path.total ?? 0) - (path.free ?? 0), locale),
            free: formatBytes(path.free ?? 0, locale),
            level: levelText,
          })}
        >
          <motion.div
            className="absolute inset-y-0 left-0 w-full origin-left rounded-full"
            style={{ background: TONE_COLOR[tone] }}
            initial={{ scaleX: reduced ? used : 0 }}
            animate={{ scaleX: used }}
            transition={reduced ? reducedPreset : smooth}
          />
          {mark !== undefined && (
            <span
              className="absolute inset-y-0 w-[2px] bg-[var(--fg-1)] opacity-90"
              style={{ left: `calc(${(mark * 100).toFixed(2)}% - 1px)` }}
              title={t('space.threshold', { free: formatBytes((path.total ?? 0) * (1 - mark), locale) })}
              aria-hidden
            />
          )}
        </div>
      )}
      <motion.div
        key={`${path.level}-${path.unavailable?.code ?? ''}`}
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        transition={reduced ? reducedPreset : stateCrossfade}
        className="flex flex-col gap-0.5 text-2xs text-fg-3"
      >
        {sizes && <span className="tnum">{sizes}</span>}
        {path.shortfall && (
          <span className="text-warn">
            {t('space.shortfall', { plan: path.shortfall.planName, needed: formatBytes(path.shortfall.needed, locale) })}
          </span>
        )}
        {unavailable && (
          <span className={cx('flex items-start gap-1', path.free === undefined ? 'text-fg-2' : '')} data-testid="space-unavailable">
            <CircleSlash size={11} aria-hidden className="mt-0.5 shrink-0" />
            {unavailable}
          </span>
        )}
        {path.measuredAt && <span>{t(path.unavailable ? 'space.lastMeasure' : 'space.measuredAt', { when: formatRelative(path.measuredAt, now, locale) })}</span>}
      </motion.div>
    </li>
  );
}

export function SpaceSection({ ctx }: ServerPanelSlotProps) {
  const { t } = useTranslation('alerts');
  const { t: tApp } = useTranslation();
  const subject = useSpaceSubject('server', ctx.serverId);
  const check = useCheckSpaceNow();
  const toast = useToasts((s) => s.push);
  if (!subject) return null;
  const offline = ctx.node.health === 'offline';
  const run = () =>
    check.mutate(
      { kind: 'server', id: ctx.serverId },
      {
        onSuccess: () => toast({ tone: 'info', text: t('space.checked') }),
        onError: (e) => {
          const key = checkErrorKey(errorCode(e));
          toast({ tone: key === 'space.busy' ? 'warn' : 'err', text: key ? t(key) : tApp('toast.commandFailed', { message: errorCode(e) }) });
        },
      },
    );
  return (
    <ServerPanelSection
      title={t('space.section')}
      index={3}
      testId="panel-space"
      aside={
        subject.enabled && (
          <Button
            size="sm"
            variant="ghost"
            icon={<HardDrive size={12} aria-hidden />}
            disabled={check.isPending || offline}
            title={offline ? t('space.offline') : undefined}
            onClick={run}
            data-testid="space-check"
          >
            {check.isPending ? t('space.checking') : t('space.check')}
          </Button>
        )
      }
    >
      {!subject.enabled ? (
        <p className="text-sm text-fg-3">{t('space.off')}</p>
      ) : subject.paths.length === 0 ? (
        <p className="text-sm text-fg-3">{t('space.never')}</p>
      ) : (
        <ul className="flex flex-col gap-4">
          {subject.paths.map((p) => (
            <SpacePathBar key={p.path} path={p} policy={subject.effective} />
          ))}
        </ul>
      )}
    </ServerPanelSection>
  );
}
