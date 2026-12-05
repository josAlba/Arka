import markUrl from '../assets/arka-mark.png';

/** Arka's mark: the app icon, a cargo ship on a wave (docs/brand). Decorative: the name sits next to it. */
export function ArkaMark({ size = 22 }: { size?: number }) {
  return (
    <img
      src={markUrl}
      width={size}
      height={size}
      alt=""
      aria-hidden
      draggable={false}
      style={{ borderRadius: 6, display: 'block' }}
    />
  );
}
