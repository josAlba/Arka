/** The history points as columns for the charts (one array per series). Pure. */
import type { MetricsHistoryDto } from '@/lib/contracts-containers';

export interface Columns {
  times: number[];
  cpuAvg: number[];
  cpuMax: number[];
  memAvg: number[];
  memMax: number[];
  rx: number[];
  tx: number[];
  read: number[];
  write: number[];
  limit?: number;
}

/** The points as columns (one array per series), oldest first. */
export function columnsOf(history: MetricsHistoryDto | undefined): Columns {
  const c: Columns = { times: [], cpuAvg: [], cpuMax: [], memAvg: [], memMax: [], rx: [], tx: [], read: [], write: [] };
  for (const p of history?.points ?? []) {
    c.times.push(Date.parse(p.at));
    c.cpuAvg.push(p.cpuAvg);
    c.cpuMax.push(p.cpuMax);
    c.memAvg.push(p.memoryAvg);
    c.memMax.push(p.memoryMax);
    c.rx.push(p.netRxBps);
    c.tx.push(p.netTxBps);
    c.read.push(p.blockReadBps);
    c.write.push(p.blockWriteBps);
    if (p.memoryLimit !== undefined) c.limit = p.memoryLimit;
  }
  return c;
}
