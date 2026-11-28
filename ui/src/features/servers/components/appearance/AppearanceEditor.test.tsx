/**
 * The appearance editor (SDD §14.4): palette and wheel (with the shift of reserved hues), the
 * live preview, the icon grid with search, and an upload with its square crop (the browser
 * decoding and the canvas are simulated: jsdom has neither).
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ACCENT_HUE, identityTones } from '@/design-system/identity';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import type { AppearanceDraft } from '../../model/appearance';
import { sourceSquare } from '../../model/crop';
import { AppearanceEditor } from './AppearanceEditor';
import { VIEW } from './ImageUpload';

const CROPPED = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3]);

vi.mock('../../model/image', () => ({
  UPLOAD_SIDE: 256,
  loadImage: vi.fn(async (url: string) => ({ url, width: 800, height: 400, element: {} })),
  renderCrop: vi.fn(async () => CROPPED),
}));

afterEach(() => {
  cleanup();
  setBackend(null);
});

function setup(initial: AppearanceDraft = { color: null, icon: null }) {
  const mock = createMockBackend({ autoStart: false, engine: { autoEveryMs: 0 } });
  const uploadImage = vi.fn(async () => ({ id: 'img-new', size: 256, bytes: CROPPED.length }));
  setBackend({ ...mock, uploadImage });
  const changes: AppearanceDraft[] = [];
  function Harness() {
    const [value, setValue] = useState(initial);
    return (
      <AppearanceEditor
        value={value}
        onChange={(v) => {
          changes.push(v);
          setValue(v);
        }}
        kind="server"
        inherited={{ hue: ACCENT_HUE, label: 'Color de Arka' }}
      />
    );
  }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <Harness />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { changes, uploadImage, last: () => changes.at(-1) };
}

describe('AppearanceEditor · colour', () => {
  it('picks a palette tone and goes back to inheriting', () => {
    const { last } = setup();
    const inherit = screen.getByRole('radio', { name: 'Color de Arka' });
    expect(inherit.getAttribute('aria-checked')).toBe('true');
    fireEvent.click(screen.getByRole('radio', { name: 'Azul' }));
    expect(last()).toEqual({ color: { kind: 'palette', color: 'identity-7' }, icon: null });
    expect(screen.getByRole('radio', { name: 'Azul' }).getAttribute('aria-checked')).toBe('true');
    // Arrow keys move through the palette.
    fireEvent.keyDown(screen.getByRole('radiogroup', { name: 'Paleta de identidad' }), { key: 'ArrowRight' });
    expect(last()?.color).toEqual({ kind: 'palette', color: 'identity-8' });
    fireEvent.click(inherit);
    expect(last()?.color).toBeNull();
  });

  it('the wheel picks a free hue and shifts the reserved ones, saying so', () => {
    const { last } = setup({ color: { kind: 'custom', hue: 112 }, icon: null });
    const wheel = screen.getByRole('slider', { name: 'Tono libre del círculo cromático' });
    expect(wheel.getAttribute('aria-valuenow')).toBe('112');
    fireEvent.keyDown(wheel, { key: 'ArrowUp', shiftKey: true });
    expect(last()?.color).toEqual({ kind: 'custom', hue: 122 });
    expect(screen.queryByRole('status')).toBeNull();
    // Down past 110° jumps over the reserved ambers and reds to 349°.
    fireEvent.keyDown(wheel, { key: 'PageDown' });
    expect(last()?.color).toEqual({ kind: 'custom', hue: 349 });
    // A pointer on the red zone (top of the wheel = 0°) shifts to 349° and explains it.
    const box = { left: 0, top: 0, width: 156, height: 156, right: 156, bottom: 156, x: 0, y: 0, toJSON: () => ({}) };
    vi.spyOn(wheel, 'getBoundingClientRect').mockReturnValue(box);
    wheel.setPointerCapture = () => undefined;
    fireEvent.pointerDown(wheel, { clientX: 78, clientY: 4, pointerId: 1 });
    expect(last()?.color).toEqual({ kind: 'custom', hue: 349 });
    expect(screen.getByRole('status').textContent).toMatch(/se reservan para errores y avisos/);
  });

  it('previews the line in the three states with the identity colour', () => {
    setup({ color: { kind: 'palette', color: 'identity-7' }, icon: null });
    const preview = screen.getByRole('figure', { name: /Vista previa de la línea/ });
    const states = [...preview.querySelectorAll('[data-preview-state]')].map((e) => e.getAttribute('data-preview-state'));
    expect(states).toEqual(['copying', 'healthy', 'warning']);
    const tones = identityTones('identity-7', 'dark');
    const strokes = [...preview.querySelectorAll('path')].map((p) => p.getAttribute('stroke'));
    expect(strokes).toContain(tones.vivid);
    expect(strokes).toContain(tones.base);
    expect(strokes).toContain(tones.muted);
    expect(preview.querySelector('[data-line-badge="warn"]')).not.toBeNull();
  });
});

describe('AppearanceEditor · icon', () => {
  it('searches the library (accents ignored) and picks an icon', () => {
    const { last } = setup();
    fireEvent.change(screen.getByRole('searchbox', { name: 'Buscar icono' }), { target: { value: 'tienda' } });
    const grid = screen.getByRole('radiogroup', { name: 'Icono' });
    expect(grid.querySelectorAll('[role="radio"]').length).toBeLessThan(5);
    fireEvent.click(screen.getByRole('radio', { name: 'Tienda' }));
    expect(last()).toEqual({ color: null, icon: { kind: 'library', key: 'store' } });
    fireEvent.change(screen.getByRole('searchbox', { name: 'Buscar icono' }), { target: { value: 'logística' } });
    expect(screen.getByRole('radio', { name: 'Logística' })).toBeTruthy();
    fireEvent.change(screen.getByRole('searchbox', { name: 'Buscar icono' }), { target: { value: 'zzz' } });
    expect(screen.getByText(/Ningún icono coincide/)).toBeTruthy();
  });

  it('"Quitar" goes back to the inherited colour and the default icon', () => {
    const { last } = setup({ color: { kind: 'palette', color: 'identity-3' }, icon: { kind: 'library', key: 'rocket' } });
    fireEvent.click(screen.getByRole('button', { name: 'Quitar' }));
    expect(last()).toEqual({ color: null, icon: null });
    expect(screen.getByRole('button', { name: 'Quitar' }).hasAttribute('disabled')).toBe(true);
  });
});

describe('AppearanceEditor · upload', () => {
  it('refuses SVG and files that are not images before sending anything', async () => {
    const { uploadImage } = setup();
    fireEvent.click(screen.getByRole('tab', { name: 'Imagen' }));
    const input = screen.getByLabelText('Elegir archivo');
    const svg = new File(['<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>'], 'logo.svg', { type: 'image/svg+xml' });
    await act(async () => {
      fireEvent.change(input, { target: { files: [svg] } });
    });
    expect((await screen.findByRole('alert')).textContent).toMatch(/SVG no se admiten/);
    const text = new File(['hola'], 'notes.png', { type: 'image/png' });
    await act(async () => {
      fireEvent.change(input, { target: { files: [text] } });
    });
    expect((await screen.findByRole('alert')).textContent).toMatch(/no es una imagen/);
    expect(uploadImage).not.toHaveBeenCalled();
  });

  it('crops (zoom and drag) and uploads the square, then uses the image', async () => {
    const createObjectURL = vi.fn(() => 'blob:photo');
    Object.assign(URL, { createObjectURL, revokeObjectURL: vi.fn() });
    const { uploadImage, last } = setup();
    fireEvent.click(screen.getByRole('tab', { name: 'Imagen' }));
    const photo = new File([CROPPED], 'photo.png', { type: 'image/png' });
    await act(async () => {
      fireEvent.change(screen.getByLabelText('Elegir archivo'), { target: { files: [photo] } });
    });
    const cropper = await screen.findByRole('img', { name: /Recorte cuadrado/ });
    // Zoom ×2 and drag to the right edge of the landscape photo.
    fireEvent.change(screen.getByRole('slider', { name: 'Zoom' }), { target: { value: '200' } });
    cropper.setPointerCapture = () => undefined;
    fireEvent.pointerDown(cropper, { clientX: 100, clientY: 100, pointerId: 1 });
    fireEvent.pointerMove(cropper, { clientX: -400, clientY: 100, pointerId: 1 });
    fireEvent.pointerUp(cropper, { pointerId: 1 });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Usar imagen' }));
    });
    const { renderCrop } = await import('../../model/image');
    const [, crop] = vi.mocked(renderCrop).mock.calls.at(-1) ?? [];
    expect(crop?.zoom).toBe(2);
    // Clamped to the right edge: the square ends at the right border of the 800 × 400 photo.
    const square = sourceSquare(800, 400, VIEW, crop ?? { zoom: 1, x: 0, y: 0 });
    expect(square.size).toBeCloseTo(200);
    expect(square.sx + square.size).toBeCloseTo(800);
    await waitFor(() => expect(uploadImage).toHaveBeenCalledWith(CROPPED));
    expect(last()).toEqual({ color: null, icon: { kind: 'image', id: 'img-new' } });
  });
});
