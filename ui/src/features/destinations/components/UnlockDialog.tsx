/**
 * Unlock an encrypted destination (SDD §16.1.3, §14.3): its password (or the recovery key),
 * "Recordar en el llavero", the padlock opening on success and a shake on a wrong password;
 * then the action that needed it runs again. Mounted once (`DestinationsHost`).
 */
import { motion, useAnimate } from 'motion/react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { alarm } from '@/design-system/motion';
import { Button, Dialog, Switch, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { errorCode, errorText } from '@/lib/errors';
import { useDestinations, useUnlockDestination } from '@/lib/ipc-destinations';
import { useToasts } from '@/shell/toasts';
import { useUnlockUi } from '../unlock';
import { FormField } from './FormField';
import { LockGlyph } from './LockGlyph';

export function UnlockDialog() {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const request = useUnlockUi((s) => s.request);
  const close = useUnlockUi((s) => s.close);
  const destinations = useDestinations();
  const unlock = useUnlockDestination();
  const toast = useToasts((s) => s.push);
  const { reduced } = useMotionPreference();
  const [scope, animate] = useAnimate<HTMLDivElement>();
  const [useRecovery, setUseRecovery] = useState(false);
  const [secret, setSecret] = useState('');
  const [remember, setRemember] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [opened, setOpened] = useState(false);
  // A new request starts clean (adjusted while rendering).
  const [seen, setSeen] = useState(request);
  if (seen !== request) {
    setSeen(request);
    setUseRecovery(false);
    setSecret('');
    setRemember(false);
    setError(null);
    setOpened(false);
  }
  const destination = destinations.data?.find((d) => d.id === request?.destinationId);
  const name = destination?.name ?? t('unlock.unknown');

  const submit = () => {
    if (!request || !secret.trim()) return;
    setError(null);
    unlock.mutate(
      { id: request.destinationId, credential: useRecovery ? { recoveryKey: secret } : { password: secret }, remember: !useRecovery && remember },
      {
        onSuccess: () => {
          setOpened(true);
          const retry = request.retry;
          // The padlock opens (300 ms), then the action runs again.
          setTimeout(
            () => {
              close();
              toast({ tone: 'ok', text: t('unlock.done') });
              retry?.();
            },
            reduced ? 120 : 420,
          );
        },
        onError: (e) => {
          const code = errorCode(e);
          setError(code === 'wrong_password' ? t('unlock.wrong') : code === 'invalid_recovery_key' ? t('unlock.invalidKey') : errorText(tr, e));
          if (!reduced && scope.current) void animate(scope.current, { x: [...alarm.x] }, { duration: alarm.duration, ease: alarm.ease });
        },
      },
    );
  };

  return (
    <Dialog
      open={request !== null}
      onOpenChange={(o) => !o && close()}
      title={t('unlock.title', { name })}
      size="sm"
      footer={
        <Button variant="primary" disabled={!secret.trim() || unlock.isPending || opened} onClick={submit} data-testid="unlock-submit">
          {t('unlock.submit')}
        </Button>
      }
    >
      <motion.div ref={scope} className="flex flex-col gap-4" data-testid="unlock-dialog">
        <div className="flex items-center gap-3">
          <span className={opened ? 'text-ok' : 'text-fg-1'}>
            <LockGlyph open={opened} />
          </span>
          <p className="text-sm text-fg-2">{t('unlock.body', { name })}</p>
        </div>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            submit();
          }}
        >
          <FormField label={useRecovery ? t('unlock.recoveryKey') : t('unlock.password')} error={error}>
            <TextInput
              type={useRecovery ? 'text' : 'password'}
              mono={useRecovery}
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
              autoComplete="off"
              autoFocus
              data-testid="unlock-secret"
            />
          </FormField>
        </form>
        <button type="button" className="self-start text-xs text-info underline-offset-2 hover:underline" onClick={() => setUseRecovery((r) => !r)}>
          {useRecovery ? t('unlock.usePassword') : t('unlock.useRecovery')}
        </button>
        {!useRecovery && (
          <label className="flex items-center gap-3 text-sm">
            <Switch checked={remember} onCheckedChange={setRemember} label={t('unlock.remember')} />
            {t('unlock.remember')}
          </label>
        )}
      </motion.div>
    </Dialog>
  );
}
