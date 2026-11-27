/** Appearance in the mock backend (SDD §6.10.1, §6.13): identities, appearance commands and images. */
import { describe, expect, it } from 'vitest';
import { ACCENT_HUE, paletteHue } from '@/design-system/identity';
import { EngineError, MockEngine } from './engine';
import { createMockBackend } from './index';
import { createRandom } from './random';
import { exampleLogoPng, sniffImage } from './png';
import { EXAMPLE_IMAGE_ID, buildBaseWorld, buildStressWorld } from './scenario';

const T0 = Date.parse('2026-11-26T12:00:00Z');

function setup() {
  const world = buildBaseWorld(T0);
  const engine = new MockEngine(world, { random: createRandom(1), autoEveryMs: 0 }, T0);
  return { world, engine };
}

describe('mock identities', () => {
  it('resolves own → group → accent, for servers, resources and groups', () => {
    const { engine } = setup();
    const dto = engine.schematic(T0);
    const server = (id: string) => dto.servers.find((s) => s.id === id)?.identity;
    // web-01 inherits Producción (identity-8) and has its own icon.
    expect(server('srv-web-01')).toMatchObject({ source: 'group', hue: paletteHue('identity-8'), icon: { kind: 'library', key: 'store' } });
    // api-02 has its own colour.
    expect(server('srv-api-02')).toMatchObject({ source: 'own', hue: paletteHue('identity-5') });
    // legacy has no group and no colour: the accent.
    expect(server('srv-legacy')).toEqual({ hue: ACCENT_HUE, source: 'accent' });
    // nas-media shows the example uploaded image.
    expect(server('srv-nas-media')?.icon).toEqual({ kind: 'image', id: EXAMPLE_IMAGE_ID });
    const shop = dto.resources.find((r) => r.id === 'plan-shop');
    expect(shop?.identity).toEqual(server('srv-web-01'));
    expect(dto.groups?.find((g) => g.id === 'grp-clientes')?.identity).toMatchObject({ source: 'own', hue: paletteHue('identity-11') });
    expect(engine.listPlans(T0).find((p) => p.id === 'plan-api')?.serverIdentity?.source).toBe('own');
  });

  it('ships a real PNG as the example image', () => {
    const png = exampleLogoPng();
    expect(sniffImage(png)).toBe('png');
    const { engine } = setup();
    expect(engine.imageUrl(EXAMPLE_IMAGE_ID)).toMatch(/^data:image\/png;base64,iVBORw0KGgo/);
  });

  it('gives thirty stress servers thirty colours and icons', () => {
    const world = buildStressWorld(T0);
    const engine = new MockEngine(world, { random: createRandom(2), autoEveryMs: 0 }, T0);
    const hues = engine.schematic(T0).servers.map((s) => s.identity.hue);
    expect(new Set(hues).size).toBeGreaterThanOrEqual(12);
    expect(engine.schematic(T0).servers.every((s) => s.identity.icon?.kind === 'library')).toBe(true);
  });
});

describe('mock appearance commands', () => {
  it('sets, shifts and removes the appearance of a server', () => {
    const { engine } = setup();
    const keys: string[][][] = [];
    engine.invalidated.on((e) => keys.push(e.keys));
    engine.setServerAppearance('srv-legacy', { color: { kind: 'custom', hue: 30 }, icon: { kind: 'library', key: 'rocket' } }, T0);
    const legacy = engine.schematic(T0).servers.find((s) => s.id === 'srv-legacy');
    // A reserved red is stored shifted, as the backend does.
    expect(legacy?.identity).toMatchObject({ source: 'own', hue: 349, color: { kind: 'custom', hue: 349 } });
    expect(keys.at(-1)).toEqual(expect.arrayContaining([['schematic'], ['servers'], ['plans']]));
    engine.setServerAppearance('srv-legacy', {}, T0);
    expect(engine.schematic(T0).servers.find((s) => s.id === 'srv-legacy')?.identity.source).toBe('accent');
    expect(() => engine.setServerAppearance('srv-legacy', { icon: { kind: 'library', key: 'skull' } }, T0)).toThrow(EngineError);
    expect(() => engine.setServerAppearance('srv-legacy', { icon: { kind: 'image', id: 'nope' } }, T0)).toThrow('image_not_found');
  });

  it('recolours a group and its servers follow', () => {
    const { engine } = setup();
    engine.setServerGroupAppearance('grp-produccion', { color: { kind: 'palette', color: 'identity-2' }, icon: { kind: 'library', key: 'rocket' } }, T0);
    const dto = engine.schematic(T0);
    expect(dto.servers.find((s) => s.id === 'srv-web-01')?.identity.hue).toBe(paletteHue('identity-2'));
    // api-02 keeps its own colour.
    expect(dto.servers.find((s) => s.id === 'srv-api-02')?.identity.hue).toBe(paletteHue('identity-5'));
    expect(engine.listActivity({}, { offset: 0, limit: 5 }).items[0]?.message).toBe('Color del grupo Producción cambiado');
  });

  it('a new group takes an unused tone of the palette', () => {
    const { engine } = setup();
    const id = engine.createServerGroup('Staging', undefined, T0);
    const group = engine.listServerGroups(T0).find((g) => g.id === id);
    expect(group?.identity.source).toBe('own');
    expect(group?.identity.color).not.toEqual({ kind: 'palette', color: 'identity-8' });
  });
});

describe('mock images', () => {
  it('accepts PNG, deduplicates and refuses SVG, unknown files and big ones', () => {
    const { engine } = setup();
    const png = exampleLogoPng(16);
    const a = engine.uploadImage(png, T0);
    expect(engine.uploadImage(png, T0).id).toBe(a.id);
    expect(engine.imageUrl(a.id)).toMatch(/^data:image\/png/);
    const svg = new TextEncoder().encode('<svg xmlns="http://www.w3.org/2000/svg"><script/></svg>');
    expect(() => engine.uploadImage(svg, T0)).toThrow('image_unsupported');
    expect(() => engine.uploadImage(new TextEncoder().encode('hello'), T0)).toThrow('image_unsupported');
    const big = new Uint8Array(5 * 1024 * 1024 + 1);
    big.set(png.subarray(0, 8));
    expect(() => engine.uploadImage(big, T0)).toThrow('image_too_large');
  });

  it('deletes an image when its last user drops it', () => {
    const { engine } = setup();
    engine.setServerAppearance('srv-nas-media', { color: { kind: 'palette', color: 'identity-2' } }, T0);
    expect(engine.imageUrl(EXAMPLE_IMAGE_ID)).toBe('');
  });

  it('the backend adapter exposes upload and URL', async () => {
    const backend = createMockBackend({ autoStart: false, engine: { autoEveryMs: 0 } });
    const result = await backend.uploadImage(exampleLogoPng(8));
    expect(backend.imageUrl(result.id)).toMatch(/^data:image\/png/);
    backend.stop();
  });
});
