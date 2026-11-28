/** Bridge: the schematic's "add server" (ghost node, empty state) opens the real server editor. */
import { useEffect } from 'react';
import { useServerEditor } from '@/features/servers/store';
import { useSchematicUi } from '../store';

export function AddServerDialog() {
  const open = useSchematicUi((s) => s.addServerOpen);
  const setOpen = useSchematicUi((s) => s.setAddServerOpen);
  const openCreate = useServerEditor((s) => s.openCreate);
  useEffect(() => {
    if (!open) return;
    openCreate();
    setOpen(false);
  }, [open, openCreate, setOpen]);
  return null;
}
