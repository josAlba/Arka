/**
 * Browser side of an image upload: decode it to know its size, and draw the chosen square to a
 * PNG. Kept apart (and mocked in tests) because jsdom has neither image decoding nor canvas.
 */
import { sourceSquare, type CropState } from './crop';

/** Side of the PNG sent to the backend (it normalises to 256 × 256 anyway). */
export const UPLOAD_SIDE = 256;

export interface LoadedImage {
  url: string;
  width: number;
  height: number;
  element: HTMLImageElement;
}

export function loadImage(url: string): Promise<LoadedImage> {
  return new Promise((resolve, reject) => {
    const element = new Image();
    element.onload = () => resolve({ url, width: element.naturalWidth, height: element.naturalHeight, element });
    element.onerror = () => reject(new Error('image_unreadable'));
    element.src = url;
  });
}

/** The square the cropper shows, as PNG bytes. */
export function renderCrop(image: LoadedImage, crop: CropState, view: number): Promise<Uint8Array> {
  const { sx, sy, size } = sourceSquare(image.width, image.height, view, crop);
  const canvas = document.createElement('canvas');
  canvas.width = UPLOAD_SIDE;
  canvas.height = UPLOAD_SIDE;
  const ctx = canvas.getContext('2d');
  if (!ctx) return Promise.reject(new Error('canvas_unavailable'));
  ctx.imageSmoothingQuality = 'high';
  ctx.drawImage(image.element, sx, sy, size, size, 0, 0, UPLOAD_SIDE, UPLOAD_SIDE);
  return new Promise((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (!blob) return reject(new Error('canvas_unavailable'));
      void blob.arrayBuffer().then((buffer) => resolve(new Uint8Array(buffer)), reject);
    }, 'image/png');
  });
}
