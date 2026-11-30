/**
 * The three states of a transit lock (SDD §14.3), shared by the schematic, the server panel
 * and the file explorer: verified, unverified (encrypted, certificate never checked) and
 * open (in clear, or it may be). Pure.
 */
import type { TransitDto } from '@/lib/contracts';

/** The i18n key of the state of a lock (its first line). */
export function securityKey(t: TransitDto): 'schematic.transit.encrypted' | 'schematic.transit.unverified' | 'schematic.transit.plain' | 'schematic.transit.mayBePlain' {
  if (t.security === 'verified') return 'schematic.transit.encrypted';
  if (t.security === 'unverified') return 'schematic.transit.unverified';
  return t.channel === 'tlsIfOffered' ? 'schematic.transit.mayBePlain' : 'schematic.transit.plain';
}

/** The advice of a lock that is not verified (its tooltip). */
export function hintKey(t: TransitDto): 'schematic.transit.howTo' | 'schematic.transit.howToVerify' | undefined {
  if (t.security === 'verified') return undefined;
  return t.security === 'unverified' || t.channel === 'tlsIfOffered' ? 'schematic.transit.howToVerify' : 'schematic.transit.howTo';
}

/** `data-transit` of a lock (tests and styles). */
export function transitAttr(t: TransitDto): 'encrypted' | 'unverified' | 'plain' {
  return t.security === 'verified' ? 'encrypted' : t.security === 'unverified' ? 'unverified' : 'plain';
}
