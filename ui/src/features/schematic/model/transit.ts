/**
 * The transit lock of a server → Mac line (SDD §14.3 "Seguridad a la vista"): closed when
 * the connection is encrypted to a verified server (SFTP, SSH tunnel, FTPS, a database with a
 * confirmed certificate), closed with a warning when it is encrypted but nobody checked the
 * certificate, open with an amber dot when the data travels (or may travel) in clear. Pure.
 */
import type { TransitChannel, TransitDto, TransitSecurity } from '@/lib/contracts';

const RANK: Record<TransitSecurity, number> = { open: 0, unverified: 1, verified: 2 };

/** One lock for a line that carries several resources: the weakest of them. */
export function aggregateTransit(items: readonly (TransitDto | undefined)[]): TransitDto | undefined {
  const known = items.filter((t): t is TransitDto => t !== undefined);
  return known.reduce<TransitDto | undefined>((worst, t) => (worst === undefined || RANK[t.security] < RANK[worst.security] ? t : worst), undefined);
}

/** The i18n key of the channel (tooltip and aria-label). */
export function transitKey<C extends TransitChannel>(channel: C): `schematic.transit.channel.${C}` {
  return `schematic.transit.channel.${channel}`;
}

export { hintKey, securityKey, transitAttr } from '@/lib/transit';
