import { onRoute } from '../model/highlight';
import { useSchematicUi } from '../store';

/** Whether an element stays lit with the current hover route. */
export function useOnRoute(element: { serverId?: string | undefined; planIds?: readonly string[] | undefined; isMac?: boolean }): boolean {
  const { serverId, planIds, isMac } = element;
  return useSchematicUi((s) =>
    onRoute(s.hover, {
      ...(serverId !== undefined ? { serverId } : {}),
      ...(planIds !== undefined ? { planIds } : {}),
      ...(isMac ? { isMac } : {}),
    }),
  );
}
