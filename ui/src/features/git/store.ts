/**
 * Ephemeral state of the Git view (SDD §14.10): which repository is open and the selected
 * commit. The repositories and their state live in react-query (`lib/ipc-git.ts`).
 */
import { create } from 'zustand';

interface GitUi {
  repoId: string | null;
  selected: string | null;
  open(repoId: string): void;
  close(): void;
  select(commit: string | null): void;
}

export const useGitUi = create<GitUi>((set) => ({
  repoId: null,
  selected: null,
  open: (repoId) => set({ repoId, selected: null }),
  close: () => set({ repoId: null, selected: null }),
  select: (selected) => set({ selected }),
}));
