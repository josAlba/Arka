/** Payloads of `run://progress`, `run://state`, `server://health`, `repository://status` and `readmodel://invalidated`. */
import type {
  ReadModelInvalidatedPayload,
  RepositoryStatusPayload,
  RunProgressPayload,
  RunStatePayload,
  ServerHealthPayload,
} from '@/bindings';
import type { ReadModelInvalidatedEvent, RepositoryStatusEvent, RunProgressDto, RunStateEvent, ServerHealthEvent } from '@/lib/contracts';
import { dropNulls } from './common';

export function runProgressFromBackend(p: RunProgressPayload): RunProgressDto[] {
  return dropNulls(p);
}

export function runStateFromBackend(p: RunStatePayload): RunStateEvent {
  return dropNulls(p);
}

export function serverHealthFromBackend(p: ServerHealthPayload): ServerHealthEvent {
  return dropNulls(p);
}

export function repositoryStatusFromBackend(p: RepositoryStatusPayload): RepositoryStatusEvent {
  return { mounted: p.mounted, freeBytes: p.freeBytes, usedByArkaBytes: p.usedByArkaBytes };
}

export function readModelInvalidatedFromBackend(p: ReadModelInvalidatedPayload): ReadModelInvalidatedEvent {
  return { keys: p.keys.map((k) => [...k]) };
}
