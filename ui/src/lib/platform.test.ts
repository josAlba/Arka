import i18next from 'i18next';
import { describe, expect, it } from 'vitest';
import app from '@/i18n';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { PLATFORM_TEXTS, TOP_BAR_HEIGHT, TRAFFIC_LIGHTS, applyPlatformTexts, backgroundSystem, detectPlatform, isPc, platformWording, resolvePlatform, titleBarInset } from './platform';

const WEBVIEW2 =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0';
const WKWEBVIEW = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)';

/** A copy of the dictionaries of the app (every namespace; the tests run with the macOS look). */
async function instance() {
  const i18n = i18next.createInstance();
  await i18n.init({
    resources: structuredClone(app.store.data),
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

  it('leaves room for the traffic lights only on macOS', () => {
    expect(titleBarInset('macos')).toBe(88);
    expect(titleBarInset('other')).toBe(88);
    expect(titleBarInset('windows')).toBe(16);
    expect(titleBarInset('linux')).toBe(16);
  });

  it('knows when the local node is a PC', () => {
    expect(isPc('windows-pc', 'macos')).toBe(true);
    expect(isPc('mac-mini', 'windows')).toBe(false);
    expect(isPc(undefined, 'windows')).toBe(true);
    expect(isPc(undefined, 'macos')).toBe(false);
  });

  it('every platform text exists in both languages and systems', async () => {
    const i18n = await instance();
    for (const lng of ['es', 'en']) {
      for (const [ns, key, source] of PLATFORM_TEXTS) {
        expect(typeof i18n.getResource(lng, ns, key), `${lng}:${ns}:${key}`).toBe('string');
        for (const os of ['windows', 'linux']) {
          expect(typeof i18n.getResource(lng, 'translation', `platform.${os}.${source}`), `${lng}:${os}:${source}`).toBe('string');
        }
      }
    }
  });

  it('uses the words of each system', async () => {
    const mac = await instance();
    applyPlatformTexts(mac, 'macos');
    expect(mac.t('schematic.mac.label')).toBe('Este Mac');
    expect(mac.t('catalog.version.showInFinder')).toBe('Mostrar en Finder');

    const win = await instance();
    applyPlatformTexts(win, 'windows');
    expect(win.t('schematic.mac.label')).toBe('Este equipo');
    expect(win.t('panel.showInFinder')).toBe('Mostrar en el Explorador');
    expect(win.t('settings.diagnostics.keychain')).toBe('Administrador de credenciales de Windows');
    expect(win.t('servers.editor.pgDumpHint')).not.toContain('brew');
    expect(win.t('bell.shortcut', { ns: 'alerts' })).toBe('Ctrl+Shift+N');
    await win.changeLanguage('en');
    expect(win.t('catalog.version.showInFinder')).toBe('Show in File Explorer');
    expect(win.t('schematic.mac.label')).toBe('This PC');

    const linux = await instance();
    applyPlatformTexts(linux, 'linux');
    expect(linux.t('schematic.mac.label')).toBe('Este equipo');
    expect(linux.t('panel.showInFinder')).toBe('Mostrar en el gestor de ficheros');
    expect(linux.t('settings.diagnostics.keychain')).toBe('Llavero del sistema');
    expect(linux.t('settings.execution.logsHint')).toContain('~/.local/share/Arka/logs/runs');
    await linux.changeLanguage('en');
    expect(linux.t('schematic.mac.label')).toBe('This computer');
    expect(linux.t('settings.diagnostics.keychain')).toBe('System keyring');
  });

  it.each(['windows', 'linux'] as const)('no text of %s names macOS things', async (os) => {
    const i18n = await instance();
    applyPlatformTexts(i18n, os);
    // The texts of the macOS settings (Dock, menu bar) are only shown there.
    const macOnly = /^tray:settings\.(dock|dockHint|(login|loginHint|closeNote)\.macos)$|^translation:model\.(mac|imac)/;
    const macWords = /\bMac\b|Finder|macOS|\bDock\b|barra de menús|menu bar|[⌘⌥⌃⇧]|\bbrew\b|Homebrew|~\/Library|\/Users\/|\/Volumes\//;
    const secrets = os === 'windows' ? /llavero|keychain/i : /keychain/i;
    const wrong: string[] = [];
    const visit = (node: unknown, path: string) => {
      if (typeof node === 'string') {
        if (!macOnly.test(path) && (macWords.test(node) || secrets.test(node))) wrong.push(`${path} = ${node}`);
      } else if (node && typeof node === 'object') {
        for (const [k, v] of Object.entries(node)) visit(v, path.endsWith(':') ? `${path}${k}` : `${path}.${k}`);
      }
    };
    for (const namespaces of Object.values(i18n.store.data)) {
      for (const [ns, bundle] of Object.entries(namespaces)) visit(bundle, `${ns}:`);
    }
    expect(wrong).toEqual([]);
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

describe('platformWording', () => {
  it('turns this Mac into this computer in Spanish and English', () => {
    expect(platformWording('Guardado en este Mac', 'windows')).toBe('Guardado en este equipo');
    expect(platformWording('El fichero ya no está en el Mac', 'linux')).toBe('El fichero ya no está en el equipo');
    expect(platformWording('Stored on this Mac', 'windows')).toBe('Stored on this PC');
    expect(platformWording('Stored on this Mac', 'linux')).toBe('Stored on this computer');
    expect(platformWording('Guardado en este Mac', 'macos')).toBe('Guardado en este Mac');
  });
  it('names the store of the passwords', () => {
    expect(platformWording('se guarda en el llavero.', 'windows')).toBe('se guarda en el Administrador de credenciales.');
    expect(platformWording('se guarda en el llavero.', 'linux')).toBe('se guarda en el llavero.');
    expect(platformWording('goes to the keychain', 'linux')).toBe('goes to the keyring');
  });
  it('writes the shortcuts with their keys', () => {
    expect(platformWording('⌘K', 'macos')).toBe('⌘K');
    expect(platformWording('pulsa ⌘⏎.', 'linux')).toBe('pulsa Ctrl+Enter.');
    expect(platformWording('⌘⇧N', 'windows')).toBe('Ctrl+Shift+N');
  });
  it('writes the example paths of the system', () => {
    expect(platformWording('/Users/ana/Documentos', 'windows')).toBe('C:\\Users\\ana\\Documentos');
    expect(platformWording('/Users/ana/Documentos', 'linux')).toBe('/home/ana/Documentos');
  });
  it('never touches model names', () => {
    expect(platformWording('iMac · MacBook · Mac mini', 'windows')).toBe('iMac · MacBook · Mac mini');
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
