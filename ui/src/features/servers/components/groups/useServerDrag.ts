/**
 * Pointer-based drag and drop for the server cards of the Servers screen.
 *
 * Tauri keeps its native drag and drop enabled for the OS file drop of the file explorer and
 * that intercepts HTML5 drag events on the desktop webview, so the cards move with pointer
 * events instead (the same technique as the schematic and the calendar, SDD §14.3, §14.16).
 * A card starts moving after a few pixels; the section under the pointer (`data-drop-group`)
 * is highlighted and, on release, the screen moves the server to that group.
 */
import { useCallback, useEffect, useRef, useState, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from 'react';

/** Data attribute of a drop zone; its value is the group id or `UNGROUPED`. */
export const GROUP_DROP_ATTR = 'data-drop-group';

const DRAG_THRESHOLD_PX = 5;
/** Controls of the card keep their own pointer gestures (menus, buttons and links). */
const INTERACTIVE = 'button, a, input, select, textarea, [role="menuitem"]';

interface DragSession {
  serverId: string;
  originKey: string;
  pointerId: number;
  startX: number;
  startY: number;
  active: boolean;
  overKey: string | null;
}

/** The group key of the section under a viewport point (`null` outside every drop zone). */
export function groupKeyAt(x: number, y: number): string | null {
  const element = typeof document === 'undefined' ? null : document.elementFromPoint(x, y);
  const zone = element?.closest<HTMLElement>(`[${GROUP_DROP_ATTR}]`);
  return zone?.getAttribute(GROUP_DROP_ATTR) ?? null;
}

export interface ServerDrag {
  /** Server being dragged (null while there is no drag). */
  draggingId: string | null;
  /** Group key under the pointer while dragging. */
  overKey: string | null;
  /** `onPointerDown` of a server card. */
  begin: (event: ReactPointerEvent<HTMLElement>, serverId: string, originKey: string) => void;
  /** `onClickCapture` of a server card: swallows the click that ends a drag. */
  consumeClick: (event: ReactMouseEvent<HTMLElement>) => void;
}

export function useServerDrag(onDrop: (serverId: string, groupKey: string) => void): ServerDrag {
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [overKey, setOverKey] = useState<string | null>(null);
  const session = useRef<DragSession | null>(null);
  const suppressClick = useRef(false);
  const drop = useRef(onDrop);

  useEffect(() => {
    drop.current = onDrop;
  }, [onDrop]);

  const reset = useCallback(() => {
    session.current = null;
    setDraggingId(null);
    setOverKey(null);
    document.body.style.userSelect = '';
    document.body.style.cursor = '';
  }, []);

  useEffect(() => {
    const move = (event: PointerEvent) => {
      const drag = session.current;
      if (!drag || event.pointerId !== drag.pointerId) return;
      if (!drag.active) {
        if (Math.hypot(event.clientX - drag.startX, event.clientY - drag.startY) < DRAG_THRESHOLD_PX) return;
        drag.active = true;
        setDraggingId(drag.serverId);
        document.body.style.userSelect = 'none';
        document.body.style.cursor = 'grabbing';
      }
      const key = groupKeyAt(event.clientX, event.clientY);
      if (key !== drag.overKey) {
        drag.overKey = key;
        setOverKey(key);
      }
    };
    const finish = (event: PointerEvent, cancelled: boolean) => {
      const drag = session.current;
      if (!drag || event.pointerId !== drag.pointerId) return;
      const target = cancelled ? null : (groupKeyAt(event.clientX, event.clientY) ?? drag.overKey);
      const active = drag.active;
      reset();
      if (!active) return;
      // The click that follows the release must not open the server detail.
      suppressClick.current = true;
      window.setTimeout(() => {
        suppressClick.current = false;
      }, 0);
      if (!cancelled && target !== null && target !== drag.originKey) drop.current(drag.serverId, target);
    };
    const up = (event: PointerEvent) => finish(event, false);
    const cancel = (event: PointerEvent) => finish(event, true);
    // Capture so Screen's Escape ("← Volver") does not fire while a drag is being cancelled.
    const keyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || !session.current) return;
      event.preventDefault();
      event.stopPropagation();
      reset();
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', cancel);
    window.addEventListener('keydown', keyDown, true);
    window.addEventListener('blur', reset);
    return () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', cancel);
      window.removeEventListener('keydown', keyDown, true);
      window.removeEventListener('blur', reset);
      document.body.style.userSelect = '';
      document.body.style.cursor = '';
    };
  }, [reset]);

  const begin = useCallback((event: ReactPointerEvent<HTMLElement>, serverId: string, originKey: string) => {
    if (event.button !== 0 || session.current) return;
    if (event.target instanceof Element && event.target.closest(INTERACTIVE)) return;
    session.current = {
      serverId,
      originKey,
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      active: false,
      overKey: null,
    };
  }, []);

  const consumeClick = useCallback((event: ReactMouseEvent<HTMLElement>) => {
    if (!suppressClick.current) return;
    suppressClick.current = false;
    event.preventDefault();
    event.stopPropagation();
  }, []);

  return { draggingId, overKey, begin, consumeClick };
}
