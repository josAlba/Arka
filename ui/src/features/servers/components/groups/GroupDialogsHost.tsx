/** Group dialogs, mounted once at the root (opened through `useGroupDialogs`). */
import { useState } from 'react';
import { useServerGroups } from '@/lib/ipc';
import { useGroupDialogs, type GroupDialog } from '../../groupDialogs';
import { DeleteGroupDialog } from './DeleteGroupDialog';
import { EditGroupDialog } from './EditGroupDialog';
import { ManageGroupsDialog } from './ManageGroupsDialog';

export function GroupDialogsHost() {
  const dialog = useGroupDialogs((s) => s.dialog);
  const open = useGroupDialogs((s) => s.open);
  const close = useGroupDialogs((s) => s.close);
  const groups = useServerGroups();
  // Keep the last dialog while it plays its exit animation; a delete from "manage" returns to it.
  const [last, setLast] = useState<GroupDialog | null>(dialog);
  const [seq, setSeq] = useState(0);
  const [returnTo, setReturnTo] = useState<GroupDialog | null>(null);
  if (dialog && dialog !== last) {
    if ((dialog.kind === 'delete' || dialog.kind === 'edit') && last?.kind === 'manage' && useGroupDialogs.getState().dialog === dialog) setReturnTo(last);
    setLast(dialog);
    setSeq(seq + 1);
  }
  const shown = dialog ?? last;
  if (!shown) return null;
  const isOpen = dialog !== null;
  const done = () => {
    if (returnTo) {
      open(returnTo);
      setReturnTo(null);
    } else close();
  };

  if (shown.kind === 'manage') {
    return <ManageGroupsDialog key={`manage-${seq}`} open={isOpen} onClose={close} createFirst={shown.create === true} />;
  }
  const group = groups.data?.find((g) => g.id === shown.groupId);
  if (!group) return null;
  if (shown.kind === 'edit') {
    return <EditGroupDialog key={`edit-${group.id}-${seq}`} group={group} focus={shown.focus} open={isOpen} onClose={done} />;
  }
  return <DeleteGroupDialog key={`delete-${group.id}-${seq}`} group={group} open={isOpen} onClose={done} />;
}
