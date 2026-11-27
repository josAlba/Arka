/**
 * Selection of the entries of a files version (step "Dónde"): a list of relative paths, each
 * meaning "this entry and everything below it" — exactly the `subset` the backend takes
 * (`in_subset`: an entry is restored when it or one of its folders is listed). `ROOT` is the
 * whole version.
 *
 * The tree loads one folder per call, so a toggle only ever needs the listings the user has
 * opened: unchecking a file inside a checked folder replaces that folder by its other children
 * (down to the file), and checking every child of a folder folds them back into the folder.
 * Pure.
 */

export const ROOT = '';

export type CheckValue = boolean | 'mixed';

/** Children (relative paths) of a loaded folder; undefined if it was never listed. */
export type ChildrenOf = (dir: string) => readonly string[] | undefined;

function parentOf(path: string): string {
  const i = path.lastIndexOf('/');
  return i === -1 ? ROOT : path.slice(0, i);
}

function isBelow(path: string, dir: string): boolean {
  return dir === ROOT ? path !== ROOT : path.startsWith(`${dir}/`);
}

/** The entry is restored (it or one of its folders is selected). */
export function isCovered(selection: readonly string[], path: string): boolean {
  return selection.some((s) => s === path || isBelow(path, s));
}

/** Checkbox of an entry: whole, part of it (something below) or nothing. */
export function checkState(selection: readonly string[], path: string): CheckValue {
  if (isCovered(selection, path)) return true;
  return selection.some((s) => isBelow(s, path)) ? 'mixed' : false;
}

/** Folds the children of `dir` into `dir` while every one of them is selected, upwards. */
function fold(selection: string[], dir: string, childrenOf: ChildrenOf): string[] {
  let sel = selection;
  let current: string | null = dir;
  while (current !== null) {
    const children = childrenOf(current);
    if (!children || children.length === 0 || !children.every((c) => sel.includes(c))) break;
    const folder: string = current;
    sel = [...sel.filter((s) => !children.includes(s)), folder];
    current = folder === ROOT ? null : parentOf(folder);
  }
  return sel;
}

/** Selects or deselects an entry (and everything below it). */
export function toggleEntry(selection: readonly string[], path: string, childrenOf: ChildrenOf): string[] {
  if (!isCovered(selection, path)) {
    const next = [...selection.filter((s) => !isBelow(s, path)), path];
    return fold(next, path === ROOT ? ROOT : parentOf(path), childrenOf);
  }
  if (selection.includes(path)) return selection.filter((s) => s !== path);
  // Covered through a folder: open that folder up to the entry, keeping its siblings.
  const owner = selection.find((s) => isBelow(path, s));
  if (owner === undefined) return [...selection];
  let next = selection.filter((s) => s !== owner);
  let dir = owner;
  while (dir !== path) {
    const children = childrenOf(dir);
    if (!children) return [...selection]; // not listed: nothing visible to keep
    const step = children.find((c) => c === path || isBelow(path, c));
    if (step === undefined) return [...selection];
    next = [...next, ...children.filter((c) => c !== step)];
    dir = step;
  }
  return next;
}

/** `subset` of the request: empty when the whole version is selected. */
export function selectionToSubset(selection: readonly string[]): string[] {
  if (selection.includes(ROOT)) return [];
  return [...new Set(selection)].sort();
}

/** Nothing selected. */
export function isEmptySelection(selection: readonly string[]): boolean {
  return selection.length === 0;
}
