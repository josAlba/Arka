import i18next from 'i18next';
import { describe, expect, it } from 'vitest';
import { en } from '@/i18n/locales/en';
import { es } from '@/i18n/locales/es';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { TOP_BAR_HEIGHT, TRAFFIC_LIGHTS, WINDOWS_TEXTS, applyPlatformTexts, backgroundSystem, detectPlatform, isPc, resolvePlatform, titleBarInset, toWindowsWording } from './platform';

const WEBVIEW2 =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0';
const WKWEBVIEW = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)';

async function instance() {
  const i18n = i18next.createInstance();
  await i18n.init({
    resources: { es: { translation: es }, en: { translation: en } },
    lng: 'es',
    interpolation: { escapeValue: false },
  });
  return i18n;
}

describe('platform', () => {
  it('detects the webview', () => {
    expect(detectPlatform(WEBVIEW2)).toBe('windows');
    expect(detectPlatform(WKWEBVIEW)).toBe('macos');
    expect(detectPlatform('Mozilla/5.0 (X11; Linux x86_64)')).toBe('linux');
    expect(detectPlatform('Mozilla/5.0 (Linux; Android 14)')).toBe('other');
    expect(resolvePlatform(false, WKWEBVIEW, '?platform=linux')).toBe('linux');
    expect(backgroundSystem('linux')).toBe('linux');
    expect(backgroundSystem('other')).toBe('macos');
    expect(detectPlatform('')).toBe('other');
  });

  it('leaves room for the traffic lights only outside Windows', () => {
    expect(titleBarInset('macos')).toBe(88);
    expect(titleBarInset('other')).toBe(88);
    expect(titleBarInset('windows')).toBe(16);
  });

  it('knows when the local node is a PC', () => {
    expect(isPc('windows-pc', 'macos')).toBe(true);
    expect(isPc('mac-mini', 'windows')).toBe(false);
    expect(isPc(undefined, 'windows')).toBe(true);
    expect(isPc(undefined, 'macos')).toBe(false);
  });

  it('every platform text exists in both languages', async () => {
    const i18n = await instance();
    for (const lng of ['es', 'en']) {
      for (const [target, source] of Object.entries(WINDOWS_TEXTS)) {
        expect(typeof i18n.getResource(lng, 'translation', target), `${lng}:${target}`).toBe('string');
        expect(typeof i18n.getResource(lng, 'translation', source), `${lng}:${source}`).toBe('string');
      }
    }
  });

  it('uses the Windows wording on Windows only', async () => {
    const mac = await instance();
    applyPlatformTexts(mac, 'macos');
    expect(mac.t('schematic.mac.label')).toBe('Este Mac');
    expect(mac.t('catalog.version.showInFinder')).toBe('Mostrar en Finder');

    const win = await instance();
    applyPlatformTexts(win, 'windows');
    expect(win.t('schematic.mac.label')).toBe('Este equipo');
    expect(win.t('panel.showInFinder')).toBe('Mostrar en el Explorador');
    expect(win.t('settings.diagnostics.keychain')).toBe('Administrador de credenciales de Windows');
    await win.changeLanguage('en');
    expect(win.t('catalog.version.showInFinder')).toBe('Show in File Explorer');
    expect(win.t('schematic.mac.label')).toBe('This PC');
  });
});

describe('resolvePlatform', () => {
  const windowsUa = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/130 Safari/537.36';
  it('trusts the user agent only inside Tauri', () => {
    expect(resolvePlatform(true, windowsUa, '')).toBe('windows');
  });
  it('uses the macOS look in a browser even with a Windows user agent', () => {
    expect(resolvePlatform(false, windowsUa, '')).toBe('macos');
  });
  it('lets ?platform=windows preview the Windows wording in a browser', () => {
    expect(resolvePlatform(false, windowsUa, '?platform=windows')).toBe('windows');
  });
});

describe('toWindowsWording', () => {
  it('turns this Mac into this computer in Spanish and English', () => {
    expect(toWindowsWording('Guardado en este Mac')).toBe('Guardado en este equipo');
    expect(toWindowsWording('El fichero ya no está en el Mac')).toBe('El fichero ya no está en el equipo');
    expect(toWindowsWording('Stored on this Mac')).toBe('Stored on this PC');
  });
  it('never touches model names', () => {
    expect(toWindowsWording('iMac · MacBook · Mac mini')).toBe('iMac · MacBook · Mac mini');
  });
});

describe('traffic lights', () => {
  it('the inset of the top bar follows the trafficLightPosition of the macOS window', () => {
    const config = JSON.parse(readFileSync(resolve(process.cwd(), '../app/tauri.macos.conf.json'), 'utf8')) as {
      app: { windows: { label: string; trafficLightPosition?: { x: number; y: number } }[] };
    };
    const main = config.app.windows.find((w) => w.label === 'main');
    expect(main?.trafficLightPosition).toEqual({ x: TRAFFIC_LIGHTS.x, y: TRAFFIC_LIGHTS.y });
    // The buttons (about 12 px) are centred on the bar.
    expect(TRAFFIC_LIGHTS.y + 6).toBe(TOP_BAR_HEIGHT / 2);
    // The logo starts after the third button and a 16 px gap.
    expect(titleBarInset('macos')).toBe(TRAFFIC_LIGHTS.x + TRAFFIC_LIGHTS.width + 16);
  });
});
