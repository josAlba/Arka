/**
 * Square crop of an uploaded image before it is sent (SDD §14.4 "Subir imagen"): pure math of
 * the cropper (zoom and drag inside a square viewport). The backend normalises the result
 * again (256 × 256 PNG), so this only frames the picture.
 */

export interface CropState {
  /** 1 = the image just covers the viewport; up to `MAX_ZOOM`. */
  zoom: number;
  /** Offset of the image centre from the viewport centre, in viewport px. */
  x: number;
  y: number;
}

export const MAX_ZOOM = 4;

export const INITIAL_CROP: CropState = { zoom: 1, x: 0, y: 0 };

/** Scale that makes the image cover a `view × view` square (its short side fits). */
export function coverScale(width: number, height: number, view: number): number {
  return view / Math.max(1, Math.min(width, height));
}

/** Keeps the image covering the viewport: the offset never shows a gap. */
export function clampCrop(crop: CropState, width: number, height: number, view: number): CropState {
  const zoom = Math.min(MAX_ZOOM, Math.max(1, crop.zoom));
  const scale = coverScale(width, height, view) * zoom;
  const maxX = Math.max(0, (width * scale - view) / 2);
  const maxY = Math.max(0, (height * scale - view) / 2);
  return { zoom, x: Math.min(maxX, Math.max(-maxX, crop.x)), y: Math.min(maxY, Math.max(-maxY, crop.y)) };
}

/** The square of the source image (in its own px) the viewport shows. */
export function sourceSquare(width: number, height: number, view: number, crop: CropState): { sx: number; sy: number; size: number } {
  const c = clampCrop(crop, width, height, view);
  const scale = coverScale(width, height, view) * c.zoom;
  const size = view / scale;
  const sx = width / 2 - c.x / scale - size / 2;
  const sy = height / 2 - c.y / scale - size / 2;
  return { sx: Math.max(0, sx), sy: Math.max(0, sy), size: Math.min(size, width, height) };
}

/** Zooms keeping the viewport centre on the same point of the image. */
export function zoomTo(crop: CropState, zoom: number, width: number, height: number, view: number): CropState {
  const ratio = zoom / crop.zoom;
  return clampCrop({ zoom, x: crop.x * ratio, y: crop.y * ratio }, width, height, view);
}
