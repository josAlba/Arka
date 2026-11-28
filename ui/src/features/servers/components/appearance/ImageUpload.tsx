/**
 * "Subir imagen" (SDD §14.4): drag & drop or a file picker, then a square crop (zoom and drag)
 * done in the browser before sending. The checks mirror the backend (PNG, JPEG, WebP or GIF,
 * 5 MB, never SVG), which normalises the result again to a 256 × 256 PNG.
 */
import { ImageUp, ZoomIn } from 'lucide-react';
import { useEffect, useId, useRef, useState, type DragEvent, type PointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import type { IdentityTones } from '@/design-system/identity';
import { Button, Slider } from '@/design-system/primitives';
import { errorText } from '@/lib/errors';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { checkUpload } from '@/lib/images';
import { useUploadImage } from '@/lib/ipc';
import { INITIAL_CROP, MAX_ZOOM, clampCrop, coverScale, zoomTo, type CropState } from '../../model/crop';
import { loadImage, renderCrop, type LoadedImage } from '../../model/image';

/** Side of the crop viewport, in px. */
export const VIEW = 184;

export function ImageUpload({
  tones,
  currentSrc,
  onUploaded,
}: {
  tones: IdentityTones;
  /** The image the server or group uses now, if any. */
  currentSrc?: string | undefined;
  onUploaded: (imageId: string) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const inputId = useId();
  const upload = useUploadImage();
  const [image, setImage] = useState<LoadedImage | null>(null);
  const [crop, setCrop] = useState<CropState>(INITIAL_CROP);
  const [error, setError] = useState<string | null>(null);
  const [over, setOver] = useState(false);
  const drag = useRef<{ x: number; y: number; from: CropState } | null>(null);

  // Release the object URL of a discarded picture.
  useEffect(() => () => (image ? URL.revokeObjectURL(image.url) : undefined), [image]);

  const accept = async (file: File | undefined) => {
    if (!file) return;
    setError(null);
    const bytes = new Uint8Array(await file.arrayBuffer());
    const problem = checkUpload(bytes);
    if (problem) {
      setError(
        problem.kind === 'size'
          ? t('appearance.upload.errors.size', { size: formatBytes(problem.bytes, locale) })
          : t(`appearance.upload.errors.${problem.kind}`),
      );
      return;
    }
    const url = URL.createObjectURL(new Blob([bytes], { type: file.type || 'application/octet-stream' }));
    try {
      setImage(await loadImage(url));
      setCrop(INITIAL_CROP);
    } catch {
      URL.revokeObjectURL(url);
      setError(t('appearance.upload.errors.read'));
    }
  };

  const use = async () => {
    if (!image) return;
    setError(null);
    try {
      const png = await renderCrop(image, crop, VIEW);
      const result = await upload.mutateAsync(png);
      onUploaded(result.id);
      setImage(null);
    } catch (e) {
      setError(e instanceof Error && e.message === 'canvas_unavailable' ? t('appearance.upload.errors.read') : errorText(t, e));
    }
  };

  const onDrop = (e: DragEvent<HTMLElement>) => {
    e.preventDefault();
    setOver(false);
    void accept(e.dataTransfer.files[0]);
  };

  if (image) {
    const scale = coverScale(image.width, image.height, VIEW) * crop.zoom;
    const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
      e.currentTarget.setPointerCapture(e.pointerId);
      drag.current = { x: e.clientX, y: e.clientY, from: crop };
    };
    const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
      const d = drag.current;
      if (!d) return;
      setCrop(clampCrop({ ...d.from, x: d.from.x + e.clientX - d.x, y: d.from.y + e.clientY - d.y }, image.width, image.height, VIEW));
    };
    return (
      <div className="flex items-center gap-5" data-cropper="">
        <div
          role="img"
          aria-label={t('appearance.upload.cropAria')}
          className="relative shrink-0 cursor-grab touch-none overflow-hidden rounded-lg bg-bg-0 active:cursor-grabbing"
          style={{ width: VIEW, height: VIEW }}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={() => (drag.current = null)}
          onPointerCancel={() => (drag.current = null)}
          onWheel={(e) => setCrop((c) => zoomTo(c, Math.min(MAX_ZOOM, Math.max(1, c.zoom - e.deltaY * 0.002)), image.width, image.height, VIEW))}
        >
          <img
            src={image.url}
            alt=""
            draggable={false}
            className="pointer-events-none absolute max-w-none select-none"
            style={{
              width: image.width * scale,
              height: image.height * scale,
              left: VIEW / 2 - (image.width * scale) / 2 + crop.x,
              top: VIEW / 2 - (image.height * scale) / 2 + crop.y,
            }}
          />
          {/* The round avatar the icon will be: outside the circle is dimmed. */}
          <span
            aria-hidden
            className="pointer-events-none absolute inset-0 rounded-lg"
            style={{ background: `radial-gradient(circle at center, transparent ${VIEW / 2 - 1}px, color-mix(in oklab, var(--bg-0) 62%, transparent) ${VIEW / 2}px)` }}
          />
          <span aria-hidden className="pointer-events-none absolute inset-0 rounded-full" style={{ boxShadow: `inset 0 0 0 2px ${tones.base}` }} />
        </div>
        <div className="flex min-w-0 flex-1 flex-col gap-3">
          <p className="text-sm font-medium text-fg-1">{t('appearance.upload.crop')}</p>
          <div className="flex items-center gap-2">
            <ZoomIn size={14} className="shrink-0 text-fg-3" aria-hidden />
            <Slider
              className="flex-1"
              value={Math.round(crop.zoom * 100)}
              min={100}
              max={MAX_ZOOM * 100}
              label={t('appearance.upload.zoom')}
              valueText={`${Math.round(crop.zoom * 100)} %`}
              onChange={(v) => setCrop((c) => zoomTo(c, v / 100, image.width, image.height, VIEW))}
            />
          </div>
          {error && (
            <p role="alert" className="text-xs text-err">
              {error}
            </p>
          )}
          <div className="flex gap-2">
            <Button variant="primary" size="sm" disabled={upload.isPending} onClick={() => void use()}>
              {upload.isPending ? t('appearance.upload.uploading') : t('appearance.upload.use')}
            </Button>
            <Button variant="ghost" size="sm" onClick={() => setImage(null)}>
              {t('appearance.upload.cancel')}
            </Button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-2">
    <div className="flex items-stretch gap-4">
      {currentSrc && (
        <figure className="flex shrink-0 flex-col items-center justify-center gap-2 px-2">
          <img src={currentSrc} alt="" className="size-16 rounded-full object-cover" style={{ boxShadow: `0 0 0 2px ${tones.base}` }} />
          <figcaption className="text-xs text-fg-3">{t('appearance.upload.current')}</figcaption>
        </figure>
      )}
      <label
        htmlFor={inputId}
        onDragOver={(e) => {
          e.preventDefault();
          setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={onDrop}
        className={cx(
          'flex min-h-[132px] flex-1 cursor-pointer flex-col items-center justify-center gap-2 rounded-lg border border-dashed px-6 py-5 text-center transition-[background-color,border-color] duration-150',
          over ? '' : 'border-border-2 hover:border-fg-3 hover:bg-hover',
        )}
        style={over ? { borderColor: tones.base, background: tones.tint } : undefined}
        data-dropzone=""
      >
        <span className="grid size-10 place-items-center rounded-full" style={{ background: tones.tint, color: tones.base }}>
          <ImageUp size={18} aria-hidden />
        </span>
        <span className="text-sm font-medium text-fg-1">{over ? t('appearance.upload.dropActive') : t('appearance.upload.drop')}</span>
        <span className="text-xs text-fg-3">
          {t('appearance.upload.or')} <span className="font-medium text-info underline-offset-2 hover:underline">{t('appearance.upload.choose')}</span>
        </span>
        <span className="text-xs text-fg-3">{t('appearance.upload.formats')}</span>
        <input
          id={inputId}
          type="file"
          accept="image/png,image/jpeg,image/webp,image/gif"
          className="sr-only"
          aria-label={t('appearance.upload.choose')}
          onChange={(e) => {
            void accept(e.target.files?.[0]);
            e.target.value = '';
          }}
        />
      </label>
    </div>
      {error && (
        <p role="alert" className="text-xs text-err">
          {error}
        </p>
      )}
    </div>
  );
}
