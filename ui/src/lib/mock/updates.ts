/**
 * Updates in the browser (SDD §16.3): up to date by default; `?update=1` has a newer version
 * (its download advances for real and then waits for the copies in progress) and
 * `?update=error` cannot reach GitHub.
 */
import type { UpdateStatusDto, UpdatesBackend } from '../contracts-updates';
import { Emitter } from './emitter';

export type MockUpdateScenario = 'none' | 'available' | 'error';

const TOTAL = 24_600_000;

export class MockUpdates {
  readonly changed = new Emitter<UpdateStatusDto>();
  status: UpdateStatusDto;
  private timer: ReturnType<typeof setInterval> | null = null;

  constructor(
    private readonly scenario: MockUpdateScenario,
    private readonly working: () => boolean,
    now: number,
  ) {
    this.status = {
      currentVersion: '0.6.0',
      phase: 'upToDate',
      available: null,
      downloadedBytes: 0,
      totalBytes: null,
      lastCheckedAt: new Date(now - 2 * 3_600_000).toISOString(),
      error: null,
      automatic: false,
      support: 'yes',
    };
    this.applyCheck(now - 2 * 3_600_000);
  }

  private set(patch: Partial<UpdateStatusDto>): void {
    this.status = { ...this.status, ...patch };
    this.changed.emit(this.status);
  }

  private applyCheck(now: number): void {
    if (this.scenario === 'error') {
      this.set({ phase: 'upToDate', error: { kind: 'check', details: 'dns error: no address' } });
      return;
    }
    const available = this.scenario === 'available' ? { version: '0.7.0', publishedAt: new Date(now - 26 * 3_600_000).toISOString() } : null;
    this.set({ available, phase: available ? 'available' : 'upToDate', error: null, lastCheckedAt: new Date(now).toISOString() });
  }

  beginCheck(): void {
    this.set({ phase: 'checking' });
  }

  endCheck(now: number): UpdateStatusDto {
    this.applyCheck(now);
    return this.status;
  }

  install(): void {
    if (!this.status.available || this.timer) return;
    this.set({ phase: 'downloading', downloadedBytes: 0, totalBytes: TOTAL, error: null });
    this.timer = setInterval(() => {
      if (this.status.phase === 'downloading') {
        const downloadedBytes = Math.min(TOTAL, this.status.downloadedBytes + TOTAL / 12);
        this.set(downloadedBytes >= TOTAL ? { downloadedBytes, phase: 'waiting' } : { downloadedBytes });
      } else if (!this.working()) {
        this.stop();
        this.set({ phase: 'installing' });
      }
    }, 150);
  }

  cancel(): void {
    if (!this.timer) return;
    this.stop();
    this.set({ phase: 'available' });
  }

  setAutomatic(automatic: boolean): void {
    this.set({ automatic });
  }

  stop(): void {
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
  }
}

export function createMockUpdates(updates: MockUpdates, delay: <T>(value: () => T, factor?: number) => Promise<T>): UpdatesBackend {
  return {
    getUpdateStatus: () => delay(() => updates.status),
    checkForUpdates: () => {
      updates.beginCheck();
      return delay(() => updates.endCheck(Date.now()), 6);
    },
    installUpdate: () => delay(() => updates.install()),
    cancelUpdate: () => delay(() => updates.cancel()),
    setAutomaticUpdates: (enabled) => delay(() => updates.setAutomatic(enabled)),
    openReleaseNotes: () => delay(() => void window.open('https://github.com/josAlba/Arka/releases', '_blank', 'noopener,noreferrer')),
    onUpdateStatus: (listener) => updates.changed.on(listener),
  };
}
