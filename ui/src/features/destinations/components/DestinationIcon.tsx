/**
 * The icon of a kind of destination (SDD §14.3 "Destinos"): this Mac, `hard-drive` for a disk,
 * `usb` for a pen drive, `server` with "NAS", a server with an arrow for SFTP / FTP, `cloud` for
 * S3-compatible storage (the provider is named in text next to it) and `globe` for WebDAV. No
 * brand logos. The at-rest padlock is a slot (`encrypted`, wave 2B-crypt).
 */
import { ArrowRight, Cloud, Globe, HardDrive, Laptop, Lock, Server, Usb } from 'lucide-react';
import type { DestinationKindDto } from '@/lib/contracts-destinations';

export function DestinationIcon({ kind, size = 18, className }: { kind: DestinationKindDto; size?: number; className?: string }) {
  switch (kind) {
    case 'thisMac':
      return <Laptop size={size} className={className} aria-hidden />;
    case 'externalDisk':
      return <HardDrive size={size} className={className} aria-hidden />;
    case 'usbStick':
      return <Usb size={size} className={className} aria-hidden />;
    case 'networkShare':
      return (
        <span className={`relative inline-flex ${className ?? ''}`} aria-hidden>
          <Server size={size} />
          <span className="absolute -right-2 -bottom-1.5 rounded-sm bg-bg-2 px-0.5 text-[8px] leading-none font-bold tracking-wide">NAS</span>
        </span>
      );
    case 'sftp':
    case 'ftp':
      return (
        <span className={`relative inline-flex ${className ?? ''}`} aria-hidden>
          <Server size={size} />
          <ArrowRight size={Math.round(size * 0.55)} className="absolute -right-1.5 -bottom-1 rounded-full bg-bg-2" strokeWidth={3} />
        </span>
      );
    case 's3Compatible':
      return <Cloud size={size} className={className} aria-hidden data-icon="cloud" />;
    case 'webDav':
      return <Globe size={size} className={className} aria-hidden data-icon="globe" />;
  }
}

/** The at-rest padlock slot (SDD §14.3 "Seguridad a la vista"): only drawn when it encrypts. */
export function AtRestLock({ encrypted, label }: { encrypted: boolean; label: string }) {
  if (!encrypted) return null;
  return (
    <span aria-label={label} title={label} className="inline-flex text-fg-2" data-testid="at-rest-lock">
      <Lock size={12} aria-hidden />
    </span>
  );
}
