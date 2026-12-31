/** What each view of the updates shows, from the status (pure). */
import type { UpdateStatusDto } from '@/lib/contracts-updates';

/** The notice of the top bar and the quick panel (`null`: nothing to say). */
export type UpdateNotice =
  | { key: 'available'; version: string }
  | { key: 'downloading'; fraction: number }
  | { key: 'waiting' }
  | { key: 'installing' };

export function downloadFraction(s: UpdateStatusDto): number | null {
  return s.totalBytes ? Math.min(1, s.downloadedBytes / s.totalBytes) : null;
}

export function updateNotice(s: UpdateStatusDto | undefined): UpdateNotice | null {
  if (!s?.available) return null;
  switch (s.phase) {
    case 'downloading':
      return { key: 'downloading', fraction: downloadFraction(s) ?? 0 };
    case 'waiting':
      return { key: 'waiting' };
    case 'installing':
      return { key: 'installing' };
    default:
      return { key: 'available', version: s.available.version };
  }
}

/** The buttons of Ajustes → Actualizaciones. */
export function updateActions(s: UpdateStatusDto): { check: boolean; install: boolean; cancel: boolean } {
  const resting = s.phase === 'idle' || s.phase === 'upToDate' || s.phase === 'available';
  return {
    check: resting || s.phase === 'checking',
    install: resting && s.available !== null && s.support !== 'development',
    cancel: s.phase === 'downloading' || s.phase === 'waiting',
  };
}
