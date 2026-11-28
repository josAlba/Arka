/**
 * Saves settings patches right away (debounced for sliders and steppers) and
 * exposes a short-lived "saved" signal for the confirmation pill.
 */
import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SettingsPatchDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { useUpdateSettings } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';

const DEBOUNCE_MS = 350;
const SAVED_MS = 1_800;

export function useSaveSettings() {
  const { t } = useTranslation();
  const update = useUpdateSettings();
  const toast = useToasts((s) => s.push);
  const [savedSeq, setSavedSeq] = useState(0);
  const [visible, setVisible] = useState(false);
  const timers = useRef(new Map<string, { id: ReturnType<typeof setTimeout>; patch: SettingsPatchDto }>());
  const hideTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mutate = update.mutate; // stable across renders

  useEffect(() => {
    const pending = timers.current;
    return () => {
      // Leaving the screen does not drop a change still waiting for its debounce: save it now.
      for (const { id, patch } of pending.values()) {
        clearTimeout(id);
        mutate(patch);
      }
      pending.clear();
      if (hideTimer.current) clearTimeout(hideTimer.current);
    };
  }, [mutate]);

  const save = useCallback(
    (patch: SettingsPatchDto) => {
      update.mutate(patch, {
        onSuccess: () => {
          setSavedSeq((n) => n + 1);
          setVisible(true);
          if (hideTimer.current) clearTimeout(hideTimer.current);
          hideTimer.current = setTimeout(() => setVisible(false), SAVED_MS);
        },
        onError: (e) => toast({ tone: 'err', text: t('settings.errors.saveFailed', { message: errorText(t, e) }) }),
      });
    },
    // `update.mutate` is stable across renders.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [toast, t],
  );

  /** Coalesces fast changes of one field (slider drags, stepper clicks). */
  const saveLater = useCallback(
    (key: string, patch: SettingsPatchDto) => {
      const prev = timers.current.get(key);
      if (prev) clearTimeout(prev.id);
      const id = setTimeout(() => {
        timers.current.delete(key);
        save(patch);
      }, DEBOUNCE_MS);
      timers.current.set(key, { id, patch });
    },
    [save],
  );

  return { save, saveLater, saved: visible, savedSeq };
}
