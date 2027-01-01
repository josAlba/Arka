import i18n from 'i18next';
import { initReactI18next } from 'react-i18next';
import { applyPlatformTexts } from '@/lib/platform';
import { en } from './locales/en';
import { es } from './locales/es';
import { containersEn, containersEs } from '@/features/containers/i18n';
import { filesEn, filesEs } from '@/features/files/i18n';
import { terminalEn, terminalEs } from '@/features/terminal/i18n';
import { gitEn, gitEs } from '@/features/git/i18n';
import { alertsEn, alertsEs } from '@/features/alerts/i18n';
import { trayEn, trayEs } from '@/features/tray/i18n';
import { destinationsEn, destinationsEs } from '@/features/destinations/i18n';
import { dailyEn, dailyEs } from '@/features/daily/i18n';
import { databasesEn, databasesEs } from '@/features/databases/i18n';
import { drillEn, drillEs } from '@/features/drill/i18n';
import { chartsEn, chartsEs } from '@/features/charts/i18n';
import { sourcesEn, sourcesEs } from '@/features/sources/i18n';
import { incrementalEn, incrementalEs } from '@/features/incremental/i18n';
import { updatesEn, updatesEs } from '@/features/updates/i18n';

export const LANGUAGES = ['es', 'en'] as const;
export type Language = (typeof LANGUAGES)[number];
const LANG_KEY = 'arka.lang';

function initialLanguage(): Language {
  try {
    const stored = globalThis.localStorage?.getItem(LANG_KEY);
    return LANGUAGES.find((l) => l === stored) ?? 'es';
  } catch {
    return 'es';
  }
}

void i18n.use(initReactI18next).init({
  // The Containers tab has its own namespace: its texts stay out of the big flat type.
  resources: {
    es: { translation: es, containers: containersEs, files: filesEs, terminal: terminalEs, git: gitEs, alerts: alertsEs, tray: trayEs, destinations: destinationsEs, daily: dailyEs, databases: databasesEs, drill: drillEs, charts: chartsEs, sources: sourcesEs, incremental: incrementalEs, updates: updatesEs },
    en: { translation: en, containers: containersEn, files: filesEn, terminal: terminalEn, git: gitEn, alerts: alertsEn, tray: trayEn, destinations: destinationsEn, daily: dailyEn, databases: databasesEn, drill: drillEn, charts: chartsEn, sources: sourcesEn, incremental: incrementalEn, updates: updatesEn },
  },
  lng: initialLanguage(),
  fallbackLng: 'es',
  interpolation: { escapeValue: false },
  returnNull: false,
});

// "Este equipo", "Mostrar en el Explorador", "Ctrl+K"… on Windows and Linux (no-op on macOS).
applyPlatformTexts(i18n);

i18n.on('languageChanged', (lng) => {
  try {
    globalThis.localStorage?.setItem(LANG_KEY, lng);
  } catch {
    // ignore unavailable storage
  }
  if (typeof document !== 'undefined') document.documentElement.lang = lng;
});

export default i18n;
