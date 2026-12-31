/**
 * The desktop platform the app runs on (macOS, Windows or Linux) and what changes with it:
 *
 * - the window chrome: on macOS the title bar is an overlay and the traffic lights sit on
 *   top of the app bar (it leaves them ~80 px); elsewhere the title bar is the native one;
 * - the wording: "Este Mac" / "Este equipo", Finder / Explorador / gestor de ficheros, the
 *   keychain / the Credential Manager / the keyring, ⌘K / Ctrl+K, example paths. The texts
 *   are written once, in the macOS wording, and {@link applyPlatformTexts} adapts them;
 * - the silhouette of the local node (`windows-pc`).
 *
 * The platform is read synchronously from the user agent of the webview (WKWebView says
 * "Macintosh", WebView2 says "Windows NT"), so it is known before the first render. Outside
 * Tauri (browser, tests) the macOS look is the default, so nothing changes there.
 */
import type { i18n as I18n } from 'i18next';
import type { MacModel } from './contracts';

export type Platform = 'macos' | 'windows' | 'linux' | 'other';

export function detectPlatform(userAgent: string | undefined = globalThis.navigator?.userAgent): Platform {
  if (!userAgent) return 'other';
  if (/Windows NT|Win64|WOW64/i.test(userAgent)) return 'windows';
  if (/Macintosh|Mac OS X/i.test(userAgent)) return 'macos';
  // WebKitGTK on a Linux desktop (never Android: Arka is a desktop app).
  if (/Linux|X11/i.test(userAgent) && !/Android/i.test(userAgent)) return 'linux';
  return 'other';
}

/**
 * The platform of the app. The user agent is trusted only inside Tauri (WKWebView or
 * WebView2): in a browser with the mock backend, or in Playwright's "Desktop Chrome" (whose
 * user agent says Windows), the macOS look is used unless `?platform=windows` (or `linux`)
 * asks for another wording to preview it.
 */
export function resolvePlatform(
  inTauri: boolean,
  userAgent: string | undefined,
  search: string | undefined,
): Platform {
  if (inTauri) return detectPlatform(userAgent);
  const forced = new URLSearchParams(search ?? '').get('platform');
  return forced === 'windows' || forced === 'linux' || forced === 'other' ? forced : 'macos';
}

export const platform: Platform = resolvePlatform(
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window,
  globalThis.navigator?.userAgent,
  globalThis.location?.search,
);

/** Height of the top bar (px): the unified toolbar the macOS traffic lights sit in (SDD §14.2). */
export const TOP_BAR_HEIGHT = 52;

/**
 * Where the macOS traffic lights are (`trafficLightPosition` of `app/tauri.macos.conf.json`, in
 * points from the top-left corner of the window): `y` puts the centre of the 12–14 px buttons on
 * the centre of the bar (20 + 6 = 26 = 52 / 2), `width` spans the three buttons (20 pt apart).
 * A test checks they match the Tauri config.
 */
export const TRAFFIC_LIGHTS = { x: 18, y: 20, width: 54 } as const;

/** The gap between the last traffic light and the logo. */
const LOGO_GAP = 16;

/**
 * Room at the left of the top bar (px): the traffic lights and a gap before the logo; Windows and
 * Linux have a native title bar, so just a margin.
 */
export function titleBarInset(p: Platform = platform): number {
  return p === 'windows' || p === 'linux' ? 16 : TRAFFIC_LIGHTS.x + TRAFFIC_LIGHTS.width + LOGO_GAP;
}

/** The local node is a PC (Windows) rather than a Mac: from the backend model, else the platform. */
export function isPc(model: MacModel | undefined, p: Platform = platform): boolean {
  return model === 'windows-pc' || (model === undefined && p === 'windows');
}

/**
 * Where Arka lives with the window closed, and its login item (SDD §14.15): one key per
 * system in the `tray` namespace (`settings.background.*`). macOS and anything unknown read
 * like macOS (the default look outside Tauri).
 */
export type BackgroundSystem = 'macos' | 'windows' | 'linux';

export function backgroundSystem(p: Platform = platform): BackgroundSystem {
  return p === 'windows' || p === 'linux' ? p : 'macos';
}

type AdaptedPlatform = 'windows' | 'linux';
type Rule = readonly [RegExp, string | ((match: string, ...groups: string[]) => string)];

function adapted(p: Platform): AdaptedPlatform | null {
  return p === 'windows' || p === 'linux' ? p : null;
}

/** `⌘⇧N` → `Ctrl+Shift+N`, `⌘⏎` → `Ctrl+Enter`. */
const SHORTCUT: Rule = [
  /([⌃⌥⇧⌘]+)([A-Z0-9⏎⇥]?)/g,
  (_match, modifiers, key) => {
    const names = [
      /[⌘⌃]/.test(modifiers) ? 'Ctrl' : '',
      modifiers.includes('⌥') ? 'Alt' : '',
      modifiers.includes('⇧') ? 'Shift' : '',
      key === '⏎' ? 'Enter' : key === '⇥' ? 'Tab' : key,
    ];
    return names.filter(Boolean).join('+');
  },
];

/**
 * The generic wording rules, in order. Model names (iMac, MacBook, Mac mini…) are never touched:
 * they are not preceded by "este/this", and a lone "Mac" is the label of an unknown model.
 */
const RULES: Readonly<Record<AdaptedPlatform, readonly Rule[]>> = {
  windows: [
    [/\b(este|del|al|el) Mac\b/gi, '$1 equipo'],
    [/\b(this|the) Mac\b/gi, '$1 PC'],
    [/^Mac$/, 'PC'],
    [/\bllavero (?:de macOS|del sistema)/gi, 'Administrador de credenciales de Windows'],
    [/\bllavero\b/gi, 'Administrador de credenciales'],
    [/\b(?:macOS|system) keychain\b/gi, 'Windows Credential Manager'],
    [/\bkeychain\b/gi, 'Credential Manager'],
    [/\ben (?:el )?Finder\b/g, 'en el Explorador'],
    [/\bin (?:the )?Finder\b/g, 'in File Explorer'],
    [/\bla barra de menús/g, 'el área de notificación'],
    [/\bmenu bar\b/g, 'notification area'],
    [/\/Users\/([^\s»”"']*)/g, (_match, rest) => `C:\\Users\\${rest.replace(/\//g, '\\')}`],
    SHORTCUT,
  ],
  linux: [
    [/\b(este|del|al|el) Mac\b/gi, '$1 equipo'],
    [/\b(this|the) Mac\b/gi, '$1 computer'],
    [/^Mac$/, 'PC'],
    [/\b(llavero) de macOS/gi, '$1 del sistema'],
    [/^macOS keychain$/, 'System keyring'],
    [/\bmacOS keychain\b/g, 'system keyring'],
    [/\bkeychain\b/g, 'keyring'],
    [/\ben (?:el )?Finder\b/g, 'en el gestor de ficheros'],
    [/\bin (?:the )?Finder\b/g, 'in the file manager'],
    [/\bla barra de menús/g, 'la bandeja del sistema'],
    [/\bmenu bar\b/g, 'system tray'],
    [/\/Users\//g, '/home/'],
    SHORTCUT,
  ],
};

/** A text written in the macOS wording, in the words of the platform. */
export function platformWording(text: string, p: Platform = platform): string {
  const os = adapted(p);
  if (!os) return text;
  return RULES[os].reduce(
    (acc, [rx, by]) => (typeof by === 'string' ? acc.replace(rx, by) : acc.replace(rx, by)),
    text,
  );
}

/**
 * Texts no generic rule can adapt (how a tool is installed, where the logs are): namespace and
 * key → the key under `platform.windows` / `platform.linux` with the whole text.
 */
export const PLATFORM_TEXTS: ReadonlyArray<readonly [ns: string, key: string, source: string]> = [
  ['translation', 'servers.editor.pgDumpHint', 'pgDumpHint'],
  ['translation', 'settings.execution.logsHint', 'logsHint'],
  ['sources', 'redis.copyNetworkHint', 'redisNetworkHint'],
];

function rewriteTree(node: unknown, p: Platform): unknown {
  if (typeof node === 'string') return platformWording(node, p);
  if (node && typeof node === 'object') {
    for (const [k, v] of Object.entries(node as Record<string, unknown>)) {
      (node as Record<string, unknown>)[k] = rewriteTree(v, p);
    }
  }
  return node;
}

/**
 * On Windows and Linux, rewrites every loaded string (all the namespaces) in the words of the
 * system and then applies {@link PLATFORM_TEXTS}. Components keep using the usual keys.
 */
export function applyPlatformTexts(i18n: I18n, p: Platform = platform): void {
  const os = adapted(p);
  if (!os) return;
  for (const [lng, namespaces] of Object.entries(i18n.store.data)) {
    for (const ns of Object.keys(namespaces)) {
      const bundle = i18n.getResourceBundle(lng, ns) as unknown;
      if (bundle) i18n.addResourceBundle(lng, ns, rewriteTree(structuredClone(bundle), p), true, true);
    }
    for (const [ns, key, source] of PLATFORM_TEXTS) {
      const text: unknown = i18n.getResource(lng, 'translation', `platform.${os}.${source}`);
      if (typeof text === 'string' && i18n.hasResourceBundle(lng, ns)) i18n.addResource(lng, ns, key, text);
    }
  }
}
