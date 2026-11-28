import { describe, expect, it } from 'vitest';
import type { DestinationDto } from '@/lib/contracts-destinations';
import { macDestinations, namesList } from './macDestinations';

const dest = (id: string, isDefault = false) => ({ id, isDefault, name: id }) as unknown as DestinationDto; // only what the model reads

describe('macDestinations', () => {
  it('lists Este Mac first and who uses each destination', () => {
    const rows = macDestinations(
      [dest('usb'), dest('mac', true)],
      [
        { name: 'shop', targets: [{ destinationId: 'mac', role: 'primary' }, { destinationId: 'usb', role: 'copy' }] },
        { name: 'www' }, // no targets: Este Mac
      ],
    );
    expect(rows.map((r) => [r.destination.id, r.primaryOf, r.copyOf])).toEqual([
      ['mac', ['shop', 'www'], []],
      ['usb', [], ['shop']],
    ]);
    expect(namesList(['a', 'b', 'c', 'd'])).toBe('a, b +2');
    expect(namesList(['a'])).toBe('a');
  });
});
