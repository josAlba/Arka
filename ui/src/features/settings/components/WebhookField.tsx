/**
 * The optional webhook (RF-21): a URL kept in the keychain (only its redacted form
 * comes back), "Probar" against the typed or the stored URL, and "Quitar".
 */
import { CircleCheck, CircleX, Link2, Send, Trash2 } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { Badge, Button, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { WebhookTestDto } from '@/lib/contracts-ops';
import { errorText } from '@/lib/errors';
import { useSetWebhook, useTestWebhook } from '@/lib/ipc-ops';
import { useToasts } from '@/shell/toasts';
import { validWebhookUrl } from '../model/settings';

export function WebhookField({ stored }: { stored: string | null }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const toast = useToasts((s) => s.push);
  const save = useSetWebhook();
  const test = useTestWebhook();
  const [editing, setEditing] = useState(stored === null);
  const [url, setUrl] = useState('');
  const [result, setResult] = useState<WebhookTestDto | null>(null);
  const typed = url.trim();
  const invalid = typed !== '' && !validWebhookUrl(typed);
  const showInput = editing || stored === null;

  const runTest = (target: string | null) => {
    setResult(null);
    test.mutate(target, {
      onSuccess: setResult,
      onError: (e) => setResult({ ok: false, status: null, error: errorText(t, e) }),
    });
  };
  const submit = () => {
    if (!validWebhookUrl(typed)) return;
    save.mutate(typed, {
      onSuccess: () => {
        setUrl('');
        setEditing(false);
        toast({ tone: 'ok', text: t('ops.notifications.saved') });
      },
      onError: (e) => toast({ tone: 'err', text: t('ops.notifications.failed', { message: errorText(t, e) }) }),
    });
  };
  const remove = () =>
    save.mutate(null, {
      onSuccess: () => {
        setResult(null);
        setEditing(true);
        toast({ tone: 'neutral', text: t('ops.notifications.removed') });
      },
      onError: (e) => toast({ tone: 'err', text: t('ops.notifications.failed', { message: errorText(t, e) }) }),
    });

  return (
    <div className="mt-1 flex flex-col gap-2.5">
      {showInput ? (
        <form
          className="flex items-start gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            submit();
          }}
        >
          <div className="min-w-0 flex-1">
            <TextInput
              mono
              type="url"
              inputMode="url"
              autoComplete="off"
              spellCheck={false}
              aria-label={t('ops.notifications.webhookUrl')}
              aria-invalid={invalid || undefined}
              placeholder={t('ops.notifications.webhookPlaceholder')}
              value={url}
              leading={<Link2 size={13} aria-hidden />}
              onChange={(e) => setUrl(e.target.value)}
            />
            {invalid && <p className="mt-1 text-xs text-err">{t('ops.notifications.invalid')}</p>}
          </div>
          <Button type="submit" variant="primary" disabled={!typed || invalid || save.isPending}>
            {t('ops.notifications.save')}
          </Button>
          <Button icon={<Send size={13} aria-hidden />} disabled={!typed || invalid || test.isPending} onClick={() => runTest(typed)}>
            {test.isPending ? t('ops.notifications.testing') : t('ops.notifications.test')}
          </Button>
          {stored !== null && (
            <Button variant="ghost" onClick={() => setEditing(false)}>
              {t('ops.notifications.cancel')}
            </Button>
          )}
        </form>
      ) : (
        <div className="flex items-center gap-2">
          <Badge tone="ok" icon={<Link2 size={12} aria-hidden />}>
            {t('ops.notifications.stored')}
          </Badge>
          <code className="num min-w-0 flex-1 truncate text-xs text-fg-2" title={stored ?? ''}>
            {stored}
          </code>
          <Button size="sm" icon={<Send size={13} aria-hidden />} disabled={test.isPending} onClick={() => runTest(null)}>
            {test.isPending ? t('ops.notifications.testing') : t('ops.notifications.test')}
          </Button>
          <Button size="sm" onClick={() => setEditing(true)}>
            {t('ops.notifications.change')}
          </Button>
          <Button size="sm" variant="danger" icon={<Trash2 size={13} aria-hidden />} disabled={save.isPending} onClick={remove}>
            {t('ops.notifications.remove')}
          </Button>
        </div>
      )}
      <AnimatePresence initial={false}>
        {result && (
          <motion.p
            key={`${result.ok}-${result.status ?? ''}-${result.error ?? ''}`}
            role="status"
            initial={{ opacity: 0, y: reduced ? 0 : -2 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
            className={result.ok ? 'flex items-center gap-1.5 text-xs text-ok' : 'flex items-center gap-1.5 text-xs text-err'}
          >
            {result.ok ? <CircleCheck size={13} aria-hidden /> : <CircleX size={13} aria-hidden />}
            {result.ok ? t('ops.notifications.testOk', { status: result.status ?? 200 }) : t('ops.notifications.testFailed', { error: result.error ?? String(result.status ?? '') })}
          </motion.p>
        )}
      </AnimatePresence>
    </div>
  );
}
