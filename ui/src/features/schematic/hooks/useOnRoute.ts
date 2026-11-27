import { onRoute, type RouteElement } from '../model/highlight';
import { useSchematicUi } from '../store';

/** Whether an element stays lit with the current hover route. */
export function useOnRoute(element: { [K in keyof RouteElement]?: RouteElement[K] | undefined }): boolean {
  const { serverId, planIds, isMac, destinationId, serverIds } = element;
  return useSchematicUi((s) =>
    onRoute(s.hover, {
      ...(serverId !== undefined ? { serverId } : {}),
      ...(planIds !== undefined ? { planIds } : {}),
      ...(isMac ? { isMac } : {}),
      ...(destinationId !== undefined ? { destinationId } : {}),
      ...(serverIds !== undefined ? { serverIds } : {}),
    }),
  );
}
