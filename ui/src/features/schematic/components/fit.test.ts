import { describe, expect, it } from 'vitest';
import { countOutside } from './fit';

describe('countOutside', () => {
  const view = { x: 0, y: 52, width: 1200, height: 700 };
  it('counts the destinations entirely out of the canvas', () => {
    expect(
      countOutside(
        [
          { x: 900, y: 200, width: 220, height: 90 }, // visible
          { x: 1180, y: 200, width: 220, height: 90 }, // partly visible: not hidden
          { x: 1300, y: 200, width: 220, height: 90 }, // right of the canvas
          { x: 400, y: 900, width: 220, height: 90 }, // below
          null, // not measured
        ],
        view,
      ),
    ).toBe(2);
  });
});
