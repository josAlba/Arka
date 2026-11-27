/**
 * The transit lock of a server → Mac line (SDD §14.3 "Seguridad a la vista"): closed when
 * the connection is encrypted (SFTP, SSH tunnel, TLS, FTPS), open with an amber dot when
 * the data travels in clear (plain FTP, a database with TLS disabled). Pure.
 */
import type { TransitChannel, TransitDto } from '@/lib/contracts';

/** One lock for a line that carries several resources: open as soon as one travels in clear. */
export function aggregateTransit(items: readonly (TransitDto | undefined)[]): TransitDto | undefined {
  const known = items.filter((t): t is TransitDto => t !== undefined);
  return known.find((t) => !t.encrypted) ?? known[0];
}

/** The i18n key of the channel (tooltip and aria-label). */
export function transitKey<C extends TransitChannel>(channel: C): `schematic.transit.channel.${C}` {
  return `schematic.transit.channel.${channel}`;
}
