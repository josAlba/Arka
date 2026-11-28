/**
 * Coalesced writes (SDD §14.3 "Disposición personal": the layout is written at most every
 * 500 ms). The first change opens a window; the changes inside it are merged and the latest
 * value is written when it closes. `flush` writes now (leaving the page). Pure: the timers
 * are injected.
 */
export interface Timers {
  set: (fn: () => void, ms: number) => unknown;
  clear: (handle: unknown) => void;
}

const browserTimers: Timers = {
  set: (fn, ms) => setTimeout(fn, ms),
  clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>), // the handle came from `set`
};

export interface Coalescer<T> {
  push: (value: T) => void;
  /** Writes what is pending now (if anything). */
  flush: () => void;
  /** Forgets what is pending. */
  cancel: () => void;
  readonly pending: boolean;
}

export function createCoalescer<T>(delayMs: number, write: (value: T) => void, timers: Timers = browserTimers): Coalescer<T> {
  let value: T | undefined;
  let has = false;
  let handle: unknown;
  const stop = () => {
    if (handle !== undefined) timers.clear(handle);
    handle = undefined;
  };
  const flush = () => {
    stop();
    if (!has) return;
    has = false;
    const out = value as T; // `has` guarantees a value was pushed
    value = undefined;
    write(out);
  };
  return {
    push: (next) => {
      value = next;
      has = true;
      handle ??= timers.set(flush, delayMs);
    },
    flush,
    cancel: () => {
      stop();
      has = false;
      value = undefined;
    },
    get pending() {
      return has;
    },
  };
}
