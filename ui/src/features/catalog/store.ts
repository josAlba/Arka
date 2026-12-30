/**
 * Ephemeral state of the Registro (zustand): active tab, filters (chips,
 * search, day picked on the heatmap) and the run whose detail is open.
 * Other screens jump here pre-filtered (`showPlanLog`, `openRun`).
 */
import { create } from 'zustand';
import type { ActivityCategory, ActivityLevel, ResourceKind, VersionDto, VersionStatusFilter } from '@/lib/contracts';

export type CatalogTab = 'versions' | 'activity' | 'report';

/** `day` = a heatmap day; the rest are the quick ranges of the date chip. */
export type RangeKind = 'day' | 'today' | '7d' | '30d';

/** Local-day range as ISO instants: [from, to). */
export interface DateRange {
  kind: RangeKind;
  from: string;
  to: string;
}

export interface CatalogFilters {
  /** Server groups (`UNGROUPED` = servers without a group). */
  groupIds: string[];
  serverIds: string[];
  planIds: string[];
  kinds: ResourceKind[];
  statuses: VersionStatusFilter[];
  categories: ActivityCategory[];
  levels: ActivityLevel[];
  range: DateRange | null;
  search: string;
}

/** Where "Buscar fichero" was opened from: it offers to search only that task or server. */
export interface FileSearchContext {
  planId?: string;
  planName?: string;
  serverId?: string;
  serverName?: string;
}

export type ReportTab = 'summary' | 'tables' | 'files' | 'warnings' | 'log';

export const EMPTY_FILTERS: CatalogFilters = {
  groupIds: [],
  serverIds: [],
  planIds: [],
  kinds: [],
  statuses: [],
  categories: [],
  levels: [],
  range: null,
  search: '',
};

interface CatalogUiState {
  tab: CatalogTab;
  filters: CatalogFilters;
  /** Run detail (Gantt + log) open over any screen. */
  runId: string | null;
  setTab: (tab: CatalogTab) => void;
  setFilters: (patch: Partial<CatalogFilters>) => void;
  resetFilters: () => void;
  /** "Ver registro" from a task: entries of that task only. */
  showPlanLog: (planId: string, tab?: CatalogTab) => void;
  openRun: (runId: string | null) => void;
  /** Report of a version (SDD §12.3) and its active tab. */
  reportVersionId: string | null;
  reportTab: ReportTab;
  openReport: (versionId: string | null, tab?: ReportTab) => void;
  setReportTab: (tab: ReportTab) => void;
  /** "Buscar fichero en todas las versiones" (`null` = closed). */
  fileSearch: FileSearchContext | null;
  openFileSearch: (context: FileSearchContext | null) => void;
  /** "Comparar con…": the version the comparison starts from. */
  compareFrom: VersionDto | null;
  openCompare: (version: VersionDto | null) => void;
  /** "No se puede reparar": the version with no sound copy left (`null` = closed). */
  lost: VersionDto | null;
  openLost: (version: VersionDto | null) => void;
}

export const useCatalogUi = create<CatalogUiState>()((set) => ({
  tab: 'versions',
  filters: EMPTY_FILTERS,
  runId: null,
  setTab: (tab) => set({ tab }),
  setFilters: (patch) => set((s) => ({ filters: { ...s.filters, ...patch } })),
  resetFilters: () => set({ filters: EMPTY_FILTERS }),
  showPlanLog: (planId, tab = 'versions') => set({ tab, filters: { ...EMPTY_FILTERS, planIds: [planId] } }),
  openRun: (runId) => set({ runId }),
  reportVersionId: null,
  reportTab: 'summary',
  openReport: (reportVersionId, reportTab = 'summary') => set({ reportVersionId, reportTab }),
  setReportTab: (reportTab) => set({ reportTab }),
  fileSearch: null,
  openFileSearch: (fileSearch) => set({ fileSearch }),
  compareFrom: null,
  openCompare: (compareFrom) => set({ compareFrom }),
  lost: null,
  openLost: (lost) => set({ lost }),
}));
