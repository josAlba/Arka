/** SSH fingerprint in readable groups, with a copy button. */
import { Check, Copy } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { IconButton } from '@/design-system/primitives';
import { chunkFingerprint } from '../model/fingerprint';

export function Fingerprint({ value }: { value: string }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const { groups } = chunkFingerprint(value);
  const copy = () => {
    void navigator.clipboard?.writeText(value).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1_600);
    });
  };
  return (
    <div className="flex items-start gap-2">
      <p className="num flex flex-1 flex-wrap gap-x-2 gap-y-1 text-[13px] leading-relaxed text-fg-1" aria-label={value}>
        {groups.map((g, i) => (
          <span key={i}>{g}</span>
        ))}
      </p>
      <IconButton
        size="sm"
        label={copied ? t('common.copied') : t('servers.tofu.copy')}
        icon={copied ? <Check size={14} className="text-ok" /> : <Copy size={14} />}
        onClick={copy}
      />
    </div>
  );
}
