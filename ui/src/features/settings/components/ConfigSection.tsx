/** Ajustes → Configuración: export and import the configuration in XML (SDD §9.5). */
import { FileDown, FileUp, LifeBuoy } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import { useDestinationsUi } from '@/features/destinations/store';
import { useOpsDialogs } from '../store/opsDialogs';
import { Row, Section } from './Section';

export function ConfigSection() {
  const { t } = useTranslation();
  const { t: td } = useTranslation('destinations');
  const openRecovery = useDestinationsUi((s) => s.openRecovery);
  const openExport = useOpsDialogs((s) => s.openExport);
  const openImport = useOpsDialogs((s) => s.openImport);
  return (
    <Section id="config" title={t('settings.sections.config')}>
      <Row
        label={t('ops.config.row')}
        hint={t('ops.config.rowHint')}
        control={
          <div className="flex items-center gap-2">
            <Button icon={<FileUp size={14} aria-hidden />} onClick={() => openExport()}>
              {t('ops.config.export')}
            </Button>
            <Button icon={<FileDown size={14} aria-hidden />} onClick={openImport}>
              {t('ops.config.import')}
            </Button>
          </div>
        }
      />
      <Row
        label={td('recovery.entry')}
        hint={td('recovery.entryHint')}
        control={
          <Button icon={<LifeBuoy size={14} aria-hidden />} onClick={() => openRecovery(true)} data-testid="settings-recovery">
            {td('recovery.entry')}
          </Button>
        }
      />
    </Section>
  );
}
