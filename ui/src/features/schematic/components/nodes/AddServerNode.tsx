import type { Node, NodeProps } from '@xyflow/react';
import { Plus } from 'lucide-react';
import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { NODE_SIZE } from '../../model/graph';
import { useOnRoute } from '../../hooks/useOnRoute';

export type AddFlowNode = Node<Record<string, unknown>, 'add'>;

/** Ghost "+" at the end of the server column (opens the wizard). */
function AddServerNodeImpl(_: NodeProps<AddFlowNode>) {
  const { t } = useTranslation();
  const lit = useOnRoute({ serverId: '__add__' });
  return (
    <div
      className="node-card group flex items-center gap-3 rounded-node border border-dashed border-border-2 px-4 text-left text-fg-3 transition-[color,border-color,background-color,opacity] duration-150 hover:border-fg-3 hover:bg-hover hover:text-fg-1"
      style={{ width: NODE_SIZE.add.width, height: NODE_SIZE.add.height, opacity: lit ? 1 : 0.3 }}
      role="button"
      aria-label={t('schematic.add.title')}
    >
      <span className="grid size-7 place-items-center rounded-full border border-border-2 transition-transform duration-150 group-hover:scale-110">
        <Plus size={15} aria-hidden />
      </span>
      <span className="flex flex-col">
        <span className="text-sm font-medium">{t('schematic.add.title')}</span>
        <span className="text-xs text-fg-3">{t('schematic.add.hint')}</span>
      </span>
    </div>
  );
}

export const AddServerNode = memo(AddServerNodeImpl);
