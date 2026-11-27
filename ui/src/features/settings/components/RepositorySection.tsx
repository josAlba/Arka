import { FolderInput, TriangleAlert } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, Tooltip } from '@/design-system/primitives';
import type { SettingsDto } from '@/lib/contracts';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useSchematic } from '@/lib/ipc';
import type { useSaveSettings } from '../hooks/useSaveSettings';
import { PathField } from './PathField';
import { Row, Section } from './Section';
import { SpaceRing } from './SpaceRing';

type Saver = ReturnType<typeof useSaveSettings>;

export function RepositorySection({ settings, saver }: { settings: SettingsDto; saver: Saver }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const local = useSchematic().data?.localNode;
  const other = local ? Math.max(0, local.totalBytes - local.freeBytes - local.usedByArkaBytes) : 0;
  const b = (n: number) => formatBytes(n, locale);
  return (
    <Section id="repository" title={t('settings.sections.repository')}>
      <Row label={t('settings.repository.location')} hint={t('settings.repository.locationHint')} htmlFor="settings-repo-path" stacked>
        <div className="mt-3 flex items-start gap-2">
          <div className="min-w-0 flex-1">
            <PathField id="settings-repo-path" value={settings.repositoryPath} onCommit={(v) => saver.save({ repositoryPath: v })} />
          </div>
          <Tooltip content={t('settings.repository.changeHint')}>
            <span tabIndex={0} className="inline-flex">
              <Button icon={<FolderInput size={14} aria-hidden />} disabled>
                {t('settings.repository.change')}
              </Button>
            </span>
          </Tooltip>
        </div>
      </Row>
      {local && (
        <Row label={t('settings.repository.space')}>
          <div className="mt-3 flex items-center gap-5">
            <SpaceRing
              total={local.totalBytes}
              free={local.freeBytes}
              arka={local.usedByArkaBytes}
              label={t('settings.repository.spaceAria', { arka: b(local.usedByArkaBytes), other: b(other), free: b(local.freeBytes), total: b(local.totalBytes) })}
            />
            <dl className="grid flex-1 grid-cols-3 gap-4">
              <Legend color="var(--accent)" label={t('settings.repository.arka')} value={b(local.usedByArkaBytes)} />
              <Legend color="var(--ring-other)" label={t('settings.repository.other')} value={b(other)} />
              <Legend outline label={t('settings.repository.free')} value={b(local.freeBytes)} sub={t('settings.repository.total', { total: b(local.totalBytes) })} />
            </dl>
          </div>
          {!local.mounted && (
            <p className="mt-3 flex items-center gap-2 rounded-sm bg-tint-warn px-3 py-2 text-xs text-warn">
              <TriangleAlert size={13} aria-hidden />
              {t('settings.repository.notMounted')}
            </p>
          )}
        </Row>
      )}
      <Row label={t('settings.repository.staging')} hint={t('settings.repository.stagingHint')} htmlFor="settings-staging" stacked>
        <div className="mt-3">
          <PathField id="settings-staging" value={settings.stagingPath} onCommit={(v) => saver.save({ stagingPath: v })} />
        </div>
      </Row>
    </Section>
  );
}

function Legend({ color, label, value, sub, outline }: { color?: string; label: string; value: string; sub?: string; outline?: boolean }) {
  return (
    <div className="min-w-0">
      <dt className="flex items-center gap-1.5 text-xs text-fg-3">
        <span
          aria-hidden
          className="size-2 rounded-full"
          style={outline ? { boxShadow: 'inset 0 0 0 1.5px var(--border-2)' } : { background: color }}
        />
        {label}
      </dt>
      <dd className="num mt-1 text-md text-fg-1">
        {value}
        {sub && <span className="ml-1.5 text-xs text-fg-3">{sub}</span>}
      </dd>
    </div>
  );
}
