import { createContext } from 'react';

/**
 * Where the sections are drawn: the side panel of the schematic (`panel`, the default) or the
 * server detail view (`card`, SDD §14.4), which reuses the same sections as cards.
 */
export const ServerSectionChrome = createContext<'panel' | 'card'>('panel');
