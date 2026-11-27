import type { Unsubscribe } from '../ipc';

/** Minimal typed pub/sub used by the mock to emulate Tauri events. */
export class Emitter<T> {
  private listeners = new Set<(payload: T) => void>();

  on(listener: (payload: T) => void): Unsubscribe {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  emit(payload: T): void {
    for (const listener of this.listeners) listener(payload);
  }
}
