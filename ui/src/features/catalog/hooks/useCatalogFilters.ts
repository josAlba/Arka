/** Memoised backend filters derived from the store (stable react-query keys). */
import { useMemo } from 'react';
import { useCatalogUi } from '../store';
import { toActivityFilter, toVersionFilter } from '../model/filters';

export function useVersionFilter() {
  const filters = useCatalogUi((s) => s.filters);
  return useMemo(() => toVersionFilter(filters), [filters]);
}

export function useActivityFilter() {
  const filters = useCatalogUi((s) => s.filters);
  return useMemo(() => toActivityFilter(filters), [filters]);
}
