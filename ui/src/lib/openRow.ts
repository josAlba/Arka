/**
 * A row or card (Tareas, Servidores) opens its detail view (SDD §14.4), except when the click or
 * the key belongs to one of its own controls (copy now / cancel, the switch, the ⋯ menu and its
 * items, a tooltip trigger) — those keep their behaviour.
 */
const CONTROLS = 'button, a, input, select, textarea, [role="switch"], [role="menuitem"], [role="menu"], [role="dialog"], [data-no-open]';

/** Whether a click on `target` inside the row `row` should open the detail. */
export function opensDetail(row: Element, target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  // Portals (the ⋯ menu, dialogs) bubble through React but are not inside the row in the DOM.
  if (!row.contains(target)) return false;
  const control = target.closest(CONTROLS);
  return control === null || control === row || !row.contains(control);
}
