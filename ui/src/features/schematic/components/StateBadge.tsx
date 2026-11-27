import { useTranslation } from 'react-i18next';
import { Badge } from '@/design-system/primitives';
import type { LineState } from '@/lib/contracts';
import { lineVisual } from '../model/lineStates';
import { StateIcon } from './StateIcon';

export function StateBadge({ state }: { state: LineState }) {
  const { t } = useTranslation();
  return (
    <Badge tone={lineVisual(state).tone} icon={<StateIcon state={state} size={12} />}>
      {t(`lineState.${state}`)}
    </Badge>
  );
}
