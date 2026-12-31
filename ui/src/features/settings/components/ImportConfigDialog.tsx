/**
 * "Importar una configuración…" (SDD §9.5): file → password (when its secrets are
 * encrypted) → preview (new, existing, invalid) → a decision per conflict (skip,
 * replace or import as a copy, with "aplicar a todos") → result. All or nothing.
 */
import { CircleAlert, CircleCheck, FileDown, FileText, Folder, HardDrive, KeyRound, ListTodo, Lock, PauseCircle, Server, Settings2, TriangleAlert } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { Badge, Button, Dialog, Field, Segmented, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { Tone } from '@/design-system/tone';
import { MAX_CONFIG_BYTES, type ImportActionDto, type ImportItemDto, type ImportPreviewDto, type ImportResultDto } from '@/lib/contracts-ops';
import { formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useImportConfig, usePreviewImport } from '@/lib/ipc-ops';
import { configErrorText } from '../model/errors';
import { applyToAll, decisionList, effectiveAction, importChangesSomething, sortItems } from '../model/config';
import { useOpsDialogs } from '../store/opsDialogs';

const STATUS_TONE: Record<ImportItemDto['status'], Tone> = { new: 'ok', conflict: 'warn', invalid: 'err' };
const KIND_ICON = { group: Folder, server: Server, destination: HardDrive, task: ListTodo, settings: Settings2 } as const;

export function ImportConfigDialog() {
  const { t } = useTranslation();
  const open = useOpsDialogs((s) => s.importOpen);
  const close = useOpsDialogs((s) => s.close);
  return (
    <Dialog open={open} onOpenChange={(o) => !o && close()} size="lg" icon={<FileDown size={17} />} title={t('ops.config.importTitle')} description={t('ops.config.importDescription')} modalLock>
      {open && <ImportFlow onDone={close} />}
    </Dialog>
  );
}

type Step =
  | { kind: 'pick' }
  | { kind: 'preview'; xml: string; name: string; password: string | null; preview: ImportPreviewDto }
  | { kind: 'result'; result: ImportResultDto };

function ImportFlow({ onDone }: { onDone: () => void }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const preview = usePreviewImport();
  const importConfig = useImportConfig();
  const [step, setStep] = useState<Step>({ kind: 'pick' });
  const [error, setError] = useState<string | null>(null);
  const [password, setPassword] = useState('');
  const [decisions, setDecisions] = useState<Record<string, ImportActionDto>>({});
  const [fallback, setFallback] = useState<ImportActionDto>('skip');
  const fileInput = useRef<HTMLInputElement>(null);

  const load = (xml: string, name: string, pw: string | null) => {
    setError(null);
    preview.mutate(
      { xml, password: pw },
      {
        onSuccess: (p) => {
          setDecisions({});
          setStep({ kind: 'preview', xml, name, password: pw, preview: p });
        },
        onError: (e) => setError(configErrorText(t, e)),
      },
    );
  };

  const onFile = async (file: File | undefined) => {
    if (!file) return;
    if (file.size > MAX_CONFIG_BYTES) {
      setError(t('ops.config.errors.config_too_large'));
      return;
    }
    load(await file.text(), file.name, null);
  };

  const fade = { initial: { opacity: 0, y: reduced ? 0 : 6 }, animate: { opacity: 1, y: 0 }, exit: { opacity: 0 }, transition: reduced ? reducedPreset : quick };

  return (
    <AnimatePresence mode="wait" initial={false}>
      {step.kind === 'pick' && (
        <motion.div key="pick" {...fade} className="flex flex-col items-center gap-3 py-8 text-center">
          <span className="grid size-12 place-items-center rounded-lg bg-hover text-fg-2">
            <FileText size={22} aria-hidden />
          </span>
          <input
            ref={fileInput}
            type="file"
            accept=".xml,application/xml,text/xml"
            aria-label={t('ops.config.file')}
            className="sr-only"
            data-testid="config-file"
            onChange={(e) => void onFile(e.target.files?.[0])}
          />
          <Button variant="primary" icon={<FileDown size={14} aria-hidden />} disabled={preview.isPending} onClick={() => fileInput.current?.click()}>
            {preview.isPending ? t('ops.config.reading') : t('ops.config.pick')}
          </Button>
          <p className="text-xs text-fg-3">{t('ops.config.pickHint')}</p>
          {error && <ErrorLine text={error} />}
        </motion.div>
      )}
      {step.kind === 'preview' && (
        <motion.div key="preview" {...fade} className="flex flex-col gap-4">
          <PreviewHeader step={step} />
          {step.preview.needsPassword ? (
            <form
              className="flex flex-col gap-3 rounded-md border border-border-1 bg-bg-2 p-4"
              onSubmit={(e) => {
                e.preventDefault();
                if (password) load(step.xml, step.name, password);
              }}
            >
              <p className="flex items-start gap-2 text-sm text-fg-2">
                <Lock size={15} className="mt-0.5 shrink-0 text-info" aria-hidden />
                {t('ops.config.needsPassword')}
              </p>
              <div className="flex items-end gap-2">
                <Field label={t('ops.config.password')} className="flex-1" error={error}>
                  {({ id, describedBy, invalid }) => (
                    <TextInput id={id} type="password" autoComplete="off" autoFocus aria-describedby={describedBy} aria-invalid={invalid || undefined} value={password} onChange={(e) => setPassword(e.target.value)} />
                  )}
                </Field>
                <Button type="submit" variant="primary" icon={<KeyRound size={14} aria-hidden />} disabled={!password || preview.isPending} className={error ? 'mb-[22px]' : ''}>
                  {t('ops.config.unlock')}
                </Button>
              </div>
            </form>
          ) : (
            <Decisions preview={step.preview} decisions={decisions} setDecisions={setDecisions} fallback={fallback} setFallback={setFallback} />
          )}
          {error && !step.preview.needsPassword && <ErrorLine text={error} />}
          <div className="flex items-center justify-between gap-3 border-t border-border-1 pt-4">
            <Button
              variant="ghost"
              onClick={() => {
                setStep({ kind: 'pick' });
                setPassword('');
                setError(null);
              }}
            >
              {t('ops.config.otherFile')}
            </Button>
            <div className="flex items-center gap-3">
              {!step.preview.needsPassword && !importChangesSomething(step.preview, decisions, fallback) && (
                <span className="text-xs text-fg-3">{t('ops.config.nothingToImport')}</span>
              )}
              <Button variant="ghost" onClick={onDone}>
                {t('common.cancel')}
              </Button>
              <Button
                variant="primary"
                icon={<FileDown size={14} aria-hidden />}
                disabled={step.preview.needsPassword || importConfig.isPending || !importChangesSomething(step.preview, decisions, fallback)}
                onClick={() => {
                  setError(null);
                  importConfig.mutate(
                    { xml: step.xml, password: step.password, decisions: decisionList(step.preview.items, decisions), defaultAction: fallback },
                    { onSuccess: (result) => setStep({ kind: 'result', result }), onError: (e) => setError(configErrorText(t, e)) },
                  );
                }}
              >
                {importConfig.isPending ? t('ops.config.importing') : t('ops.config.importButton')}
              </Button>
            </div>
          </div>
        </motion.div>
      )}
      {step.kind === 'result' && (
        <motion.div key="result" {...fade}>
          <ResultView result={step.result} onDone={onDone} />
        </motion.div>
      )}
    </AnimatePresence>
  );
}

function ErrorLine({ text }: { text: string }) {
  return (
    <p role="alert" className="flex items-center gap-1.5 text-sm text-err">
      <CircleAlert size={14} aria-hidden />
      {text}
    </p>
  );
}

function PreviewHeader({ step }: { step: Extract<Step, { kind: 'preview' }> }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const p = step.preview;
  return (
    <div className="flex items-center gap-3 rounded-md border border-border-1 bg-bg-2 px-4 py-3">
      <FileText size={18} className="shrink-0 text-fg-3" aria-hidden />
      <div className="min-w-0 flex-1">
        <p className="truncate text-sm font-medium text-fg-1">{step.name}</p>
        <p className="tnum text-xs text-fg-3">
          {t('ops.config.fileInfo', { version: p.formatVersion, date: p.exportedAt ? formatDateTime(p.exportedAt, locale) : '—' })}
        </p>
      </div>
      {p.encrypted && (
        <Badge tone="info" icon={<Lock size={12} aria-hidden />}>
          {t('ops.config.encryptedBadge')}
        </Badge>
      )}
    </div>
  );
}

function Decisions({
  preview,
  decisions,
  setDecisions,
  fallback,
  setFallback,
}: {
  preview: ImportPreviewDto;
  decisions: Record<string, ImportActionDto>;
  setDecisions: (d: Record<string, ImportActionDto>) => void;
  fallback: ImportActionDto;
  setFallback: (a: ImportActionDto) => void;
}) {
  const { t } = useTranslation();
  const conflicts = preview.items.filter((i) => i.status === 'conflict').length;
  const options = [
    { value: 'skip' as const, label: t('ops.config.action.skip') },
    { value: 'replace' as const, label: t('ops.config.action.replace') },
    { value: 'copy' as const, label: t('ops.config.action.copy') },
  ];
  return (
    <section className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-3">
        <p className="tnum text-xs text-fg-2" role="status">
          {t('ops.config.counts', preview.counts)}
        </p>
        {conflicts > 0 && (
          <div className="flex items-center gap-2">
            <span className="text-xs text-fg-3">{t('ops.config.applyAll')}</span>
            <Segmented
              size="sm"
              label={t('ops.config.applyAll')}
              value={fallback}
              options={options}
              onChange={(a) => {
                setFallback(a);
                setDecisions(applyToAll(preview.items, a));
              }}
            />
          </div>
        )}
      </div>
      <ul className="max-h-[42vh] divide-y divide-border-1 overflow-y-auto overscroll-contain rounded-md border border-border-1 bg-bg-2" data-testid="import-items">
        {sortItems(preview.items).map((item) => {
          const Icon = KIND_ICON[item.kind];
          const action = effectiveAction(item, decisions, fallback);
          return (
            <li key={item.key} className="flex items-center gap-3 px-3 py-2.5" data-status={item.status} data-key={item.key}>
              <Icon size={14} className="shrink-0 text-fg-3" aria-label={t(`ops.config.kind.${item.kind}`)} />
              <div className="min-w-0 flex-1">
                <p className="flex items-center gap-2 truncate text-sm text-fg-1">
                  <span className="truncate">{item.name}</span>
                  {item.parent && <span className="truncate text-xs text-fg-3">· {item.parent}</span>}
                  {item.secrets > 0 && <span className="shrink-0 text-xs text-fg-3">· {t('ops.config.secretsCount', { count: item.secrets })}</span>}
                </p>
                {item.status === 'invalid' && item.reason && <p className="mt-0.5 text-xs text-err">{item.reason}</p>}
                {item.status === 'conflict' && item.existing && item.existing !== item.name && <p className="mt-0.5 text-xs text-fg-3">{t('ops.config.existing', { name: item.existing })}</p>}
              </div>
              <Badge tone={STATUS_TONE[item.status]} icon={item.status === 'invalid' ? <TriangleAlert size={11} aria-hidden /> : undefined} className="h-[22px] shrink-0">
                {t(`ops.config.status.${item.status}`)}
              </Badge>
              <span className="w-[230px] shrink-0 text-right">
                {item.status === 'conflict' ? (
                  <Segmented
                    size="sm"
                    label={t('ops.config.decisionFor', { name: item.name })}
                    value={action === 'create' ? 'skip' : action}
                    options={item.kind === 'settings' ? options.filter((o) => o.value !== 'copy') : options}
                    onChange={(a) => setDecisions({ ...decisions, [item.key]: a })}
                  />
                ) : (
                  <span className="text-xs text-fg-3">{t(`ops.config.action.${action}`)}</span>
                )}
              </span>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

function ResultView({ result, onDone }: { result: ImportResultDto; onDone: () => void }) {
  const { t } = useTranslation();
  const rows: [string, ImportResultDto['groups']][] = [
    [t('ops.config.result.groups'), result.groups],
    [t('ops.config.result.servers'), result.servers],
    [t('ops.config.result.destinations'), result.destinations],
    [t('ops.config.result.tasks'), result.tasks],
  ];
  return (
    <div className="flex flex-col gap-4" data-testid="import-result">
      <p className="flex items-center gap-2 text-md font-semibold text-fg-1">
        <CircleCheck size={18} className="text-ok" aria-hidden />
        {t('ops.config.result.title')}
      </p>
      <dl className="grid grid-cols-[120px_1fr] gap-x-4 gap-y-2 rounded-md border border-border-1 bg-bg-2 px-4 py-3">
        {rows.map(([k, tally]) => (
          <div key={k} className="contents">
            <dt className="text-sm text-fg-2">{k}</dt>
            <dd className="tnum text-sm text-fg-1">{t('ops.config.result.tally', { ...tally })}</dd>
          </div>
        ))}
      </dl>
      <ul className="flex flex-col gap-1.5 text-sm">
        {result.settings && (
          <li className="flex items-center gap-2 text-fg-2">
            <Settings2 size={14} aria-hidden />
            {t('ops.config.result.settings')}
          </li>
        )}
        {result.pausedTasks > 0 && (
          <li className="flex items-center gap-2 text-fg-2">
            <PauseCircle size={14} className="text-info" aria-hidden />
            {t('ops.config.result.paused', { count: result.pausedTasks })}
          </li>
        )}
      </ul>
      {result.missingSecrets.length > 0 && (
        <div className="rounded-md border border-border-1 bg-tint-warn px-4 py-3">
          <p className="flex items-center gap-2 text-sm font-medium text-warn">
            <KeyRound size={14} aria-hidden />
            {t('ops.config.result.missing')}
          </p>
          <ul className="mt-1.5 flex flex-wrap gap-1.5">
            {result.missingSecrets.map((m) => (
              <li key={`${m.server}-${m.access}`}>
                <Badge className="h-[22px]">{`${m.server} · ${t(`access.${m.access}`)}`}</Badge>
              </li>
            ))}
          </ul>
        </div>
      )}
      {result.missingDestinationSecrets.length > 0 && (
        <div className="rounded-md border border-border-1 bg-tint-warn px-4 py-3">
          <p className="flex items-center gap-2 text-sm font-medium text-warn">
            <KeyRound size={14} aria-hidden />
            {t('ops.config.result.missingDestinations')}
          </p>
          <ul className="mt-1.5 flex flex-wrap gap-1.5">
            {result.missingDestinationSecrets.map((name) => (
              <li key={name}>
                <Badge className="h-[22px]">{name}</Badge>
              </li>
            ))}
          </ul>
        </div>
      )}
      <div className="flex justify-end border-t border-border-1 pt-4">
        <Button variant="primary" onClick={onDone}>
          {t('ops.config.result.done')}
        </Button>
      </div>
    </div>
  );
}
