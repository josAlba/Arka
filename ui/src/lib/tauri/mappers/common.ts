/**
 * Shared helpers of the mappers between the generated bindings (`bindings.ts`)
 * and the UI contracts (`contracts.ts`). Every mapper is pure.
 */

/** Keys of `T` whose type admits `null` (`x?: T | null`, `x: T | null`). */
type NullableKeys<T> = { [K in keyof T]-?: null extends T[K] ? K : never }[keyof T];

/**
 * `T` without `null`: the bindings send optional values as `x?: T | null` and
 * the contracts use `x?: T`. Nullable keys become optional.
 */
export type NoNulls<T> = T extends readonly (infer U)[]
  ? NoNulls<U>[]
  : T extends object
    ? { [K in Exclude<keyof T, NullableKeys<T>>]: NoNulls<T[K]> } & { [K in NullableKeys<T>]?: NoNulls<Exclude<T[K], null>> }
    : T;

/** Deep copy of `value` without `null`/`undefined` object fields (`null` → absent). */
export function dropNulls<T>(value: T): NoNulls<T> {
  return strip(value) as NoNulls<T>;
}

function strip(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(strip);
  if (value !== null && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value)) {
      if (v !== null && v !== undefined) out[k] = strip(v);
    }
    return out;
  }
  return value;
}

/** `null` → `undefined`. */
export function opt<T>(value: T | null | undefined): T | undefined {
  return value ?? undefined;
}

/** `{ key: value }` when `value` is present, `{}` otherwise (spread into literals). */
export function some<K extends string, V>(key: K, value: V | null | undefined): Partial<Record<K, V>> {
  return value === null || value === undefined ? {} : ({ [key]: value } as Record<K, V>);
}
