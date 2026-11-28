import { create } from 'zustand';
import type { Tone } from '@/design-system/tone';

export interface Toast {
  id: number;
  tone: Tone;
  text: string;
  /** An optional action button ("Ver"). */
  action?: { label: string; run: () => void };
  /** How long it stays (default 4.5 s): "Deshacer" lasts 10 s. */
  ttlMs?: number;
}

interface ToastState {
  toasts: Toast[];
  push: (toast: Omit<Toast, 'id'>) => void;
  dismiss: (id: number) => void;
}

let nextId = 1;
const TTL_MS = 4_500;
const MAX = 4;

export const useToasts = create<ToastState>()((set, get) => ({
  toasts: [],
  push: (toast) => {
    const id = nextId++;
    set({ toasts: [...get().toasts, { ...toast, id }].slice(-MAX) });
    setTimeout(() => get().dismiss(id), toast.ttlMs ?? TTL_MS);
  },
  dismiss: (id) => set({ toasts: get().toasts.filter((t) => t.id !== id) }),
}));
