/**
 * The recovery sheet (SDD §16.1.10): the 24 words that open the copies without the password,
 * printable (a print stylesheet hides the rest of the app) and copyable, and how to open the
 * copies without Arka: with the `age` CLI (zip versions) or with `arka-restore` (every
 * version, incremental ones included: SDD §16.4).
 */
import { Copy, Printer } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, Checkbox } from '@/design-system/primitives';
import { useToasts } from '@/shell/toasts';

export function RecoverySheet({
  name,
  words,
  saved,
  onSaved,
}: {
  name: string;
  words: string[] | undefined;
  saved: boolean;
  onSaved: (saved: boolean) => void;
}) {
  const { t } = useTranslation('destinations');
  const toast = useToasts((s) => s.push);
  if (!words) return <p className="text-sm text-fg-3">{t('crypto.sheet.loading')}</p>;
  const copy = () => {
    void navigator.clipboard?.writeText(words.join(' ')).then(
      () => toast({ tone: 'ok', text: t('crypto.sheet.copied') }),
      () => undefined,
    );
  };
  return (
    <section className="recovery-sheet flex flex-col gap-3 rounded-md border border-border-2 bg-bg-1 p-4" data-testid="recovery-sheet">
      <div className="flex items-start gap-3">
        <div className="min-w-0 flex-1">
          <h4 className="font-semibold text-fg-1">{t('crypto.sheet.title')}</h4>
          <p className="mt-1 text-xs text-fg-2">{t('crypto.sheet.intro', { name })}</p>
        </div>
        <div className="recovery-sheet-actions flex shrink-0 gap-2">
          <Button size="sm" icon={<Printer size={13} aria-hidden />} onClick={() => window.print()}>
            {t('crypto.sheet.print')}
          </Button>
          <Button size="sm" icon={<Copy size={13} aria-hidden />} onClick={copy}>
            {t('crypto.sheet.copy')}
          </Button>
        </div>
      </div>
      <ol className="num grid grid-cols-4 gap-x-4 gap-y-1 font-mono text-sm" aria-label={t('crypto.sheet.words')} data-testid="recovery-words">
        {words.map((w, i) => (
          <li key={`${i}-${w}`} className="flex gap-2">
            <span className="w-5 text-right text-fg-3">{i + 1}</span>
            <span className="text-fg-1">{w}</span>
          </li>
        ))}
      </ol>
      <div className="text-xs text-fg-2">
        <p className="font-medium text-fg-1">{t('crypto.sheet.cliTitle')}</p>
        <p className="mt-1">{t('crypto.sheet.cli1')}</p>
        <code className="block font-mono text-fg-1">age -d .arka/keys/identity.age &gt; id.txt</code>
        <p className="mt-1">{t('crypto.sheet.cli2')}</p>
        <code className="block font-mono text-fg-1">age -d .arka/keys/identity.recovery.age &gt; id.txt</code>
        <p className="mt-1">{t('crypto.sheet.cli3')}</p>
        <code className="block font-mono text-fg-1">age -d -i id.txt versión.zip.age &gt; versión.zip</code>
      </div>
      <div className="text-xs text-fg-2" data-testid="recovery-sheet-restore">
        <p className="font-medium text-fg-1">{t('crypto.sheet.restoreTitle')}</p>
        <p className="mt-1">{t('crypto.sheet.restore1')}</p>
        <code className="block font-mono text-fg-1">arka-restore list &lt;carpeta&gt;</code>
        <p className="mt-1">{t('crypto.sheet.restore2')}</p>
        <code className="block font-mono text-fg-1">arka-restore restore &lt;carpeta&gt; &lt;versión&gt; &lt;destino&gt;</code>
      </div>
      <label className="recovery-sheet-actions flex items-center gap-2 text-sm text-fg-1">
        <Checkbox checked={saved} onChange={onSaved} label={t('crypto.sheet.saved')} />
        <span>{t('crypto.sheet.saved')}</span>
      </label>
    </section>
  );
}
