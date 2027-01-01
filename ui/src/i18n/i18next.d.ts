import 'i18next';
import type { es } from './locales/es';
import type { containersEs } from '@/features/containers/i18n';
import type { filesEs } from '@/features/files/i18n';
import type { terminalEs } from '@/features/terminal/i18n';
import type { gitEs } from '@/features/git/i18n';
import type { alertsEs } from '@/features/alerts/i18n';
import type { trayEs } from '@/features/tray/i18n';
import type { destinationsEs } from '@/features/destinations/i18n';
import type { dailyEs } from '@/features/daily/i18n';
import type { databasesEs } from '@/features/databases/i18n';
import type { drillEs } from '@/features/drill/i18n';
import type { chartsEs } from '@/features/charts/i18n';
import type { sourcesEs } from '@/features/sources/i18n';
import type { incrementalEs } from '@/features/incremental/i18n';
import type { updatesEs } from '@/features/updates/i18n';

/** "a.b.c" paths of the leaves of a dictionary. */
type Leaves<T, P extends string = ''> = {
  [K in keyof T & string]: T[K] extends string ? `${P}${K}` : Leaves<T[K], `${P}${K}.`>;
}[keyof T & string];

/**
 * The dictionary flattened to `{ "tasks.title": string, … }`: keys stay fully
 * typed (plurals and interpolation too), but i18next no longer walks a deep
 * literal tree on every `t()` — with every screen's texts that walk exceeded
 * tsc's instantiation limit (TS2589).
 */
type Flat = { [K in Leaves<typeof es>]: string };

declare module 'i18next' {
  interface CustomTypeOptions {
    defaultNS: 'translation';
    keySeparator: false;
    resources: {
      translation: Flat;
      containers: { [K in Leaves<typeof containersEs>]: string };
      files: { [K in Leaves<typeof filesEs>]: string };
      terminal: { [K in Leaves<typeof terminalEs>]: string };
      git: { [K in Leaves<typeof gitEs>]: string };
      alerts: { [K in Leaves<typeof alertsEs>]: string };
      tray: { [K in Leaves<typeof trayEs>]: string };
      destinations: { [K in Leaves<typeof destinationsEs>]: string };
      daily: { [K in Leaves<typeof dailyEs>]: string };
      databases: { [K in Leaves<typeof databasesEs>]: string };
      drill: { [K in Leaves<typeof drillEs>]: string };
      charts: { [K in Leaves<typeof chartsEs>]: string };
      sources: { [K in Leaves<typeof sourcesEs>]: string };
      updates: { [K in Leaves<typeof updatesEs>]: string };
      incremental: { [K in Leaves<typeof incrementalEs>]: string };
    };
  }
}
