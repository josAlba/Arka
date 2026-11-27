/**
 * Tables of the mock data explorer: what a MySQL dump of the simulated shops, APIs and CRMs
 * would hold once converted to SQLite (SDD §14.13) — columns with their original and
 * translated types, the original `CREATE TABLE`, and deterministic rows with the awkward
 * values a real dump has: NULLs, zero dates, exact decimals, JSON with escapes, emojis,
 * long texts and a few product photos as PNG BLOBs.
 */
import type { ColumnKind, ExplorerColumnDto, ExplorerIndexDto } from '../contracts-explorer';
import { encodePng } from './png';
import { between, createRandom, hex, pick, type Random } from './random';

export type MockValue = string | number | Uint8Array | null;

export interface MockColumn extends ExplorerColumnDto {
  make(i: number, r: Random, rows: number): MockValue;
}

export interface MockTableSchema {
  name: string;
  columns: MockColumn[];
  indexes: ExplorerIndexDto[];
  createSql: string;
  warnings: string[];
}

const SQLITE: Record<ColumnKind, string> = {
  integer: 'INTEGER',
  real: 'REAL',
  decimal: 'TEXT',
  boolean: 'INTEGER',
  text: 'TEXT',
  date: 'TEXT',
  dateTime: 'TEXT',
  time: 'TEXT',
  json: 'TEXT',
  enum: 'TEXT',
  binary: 'BLOB',
  bit: 'INTEGER',
  uuid: 'TEXT',
  array: 'TEXT',
  other: 'TEXT',
};

function col(name: string, originalType: string, kind: ColumnKind, make: MockColumn['make'], opts: { nullable?: boolean; pk?: boolean; sqlite?: string } = {}): MockColumn {
  return { name, originalType, sqliteType: opts.sqlite ?? SQLITE[kind], kind, nullable: opts.nullable ?? false, primaryKey: opts.pk ?? false, make };
}

const FIRST = ['Lucía', 'Hugo', 'Martina', 'Mateo', 'Sofía', 'Leo', 'Valeria', 'Daniel', 'Paula', 'Álvaro', 'Noa', 'Iker', 'Zoë', 'Joan', 'Aitana', 'Nicolás'];
const LAST = ['García', 'Martínez', 'López', 'Sánchez', 'Pérez', "O'Connor", 'Gómez', 'Fernández', 'Ruiz', 'Díaz', 'Moreno', 'Muñoz', 'Álvarez', 'Romero'];
const CITIES = ['Madrid', 'Barcelona', 'Valencia', 'Sevilla', 'Bilbao', 'Zaragoza', 'Málaga', 'A Coruña', 'Lisboa', 'Porto'];
const PRODUCTS = ['Camiseta', 'Sudadera', 'Taza', 'Mochila', 'Gorra', 'Botella', 'Cuaderno', 'Lámpara', 'Altavoz', 'Funda', 'Auriculares', 'Teclado'];
const ADJ = ['azul', 'negra', 'eco', 'XL', 'vintage', 'pro', 'mini', 'térmica', 'de viaje', 'edición 2026'];
const STATUSES = ['pending', 'paid', 'shipped', 'delivered', 'cancelled', 'refunded'];
const ACTIONS = ['order.created', 'order.paid', 'customer.updated', 'product.price_changed', 'refund.issued', 'login'];

const BASE = Date.UTC(2023, 0, 1);
const DAY = 86_400_000;
const dt = (ms: number) => new Date(ms).toISOString().slice(0, 19).replace('T', ' ');
const date = (ms: number) => new Date(ms).toISOString().slice(0, 10);
const money = (r: Random, min: number, max: number) => between(r, min, max).toFixed(2);
const when = (i: number, rows: number, r: Random) => BASE + Math.floor(((i + r()) / Math.max(1, rows)) * 1_060 * DAY);
const nameOf = (r: Random) => `${pick(r, FIRST)} ${pick(r, LAST)}`;
const slug = (s: string) => s.normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().replace(/[^a-z0-9]+/g, '.');

/** A 32 × 32 product photo: a soft gradient with a stripe, one hue per product. */
function photo(seed: number): Uint8Array {
  const size = 32;
  const r = createRandom(seed);
  const [h1, h2] = [between(r, 0, 255), between(r, 0, 255)];
  const rgba = new Uint8Array(size * size * 4);
  for (let y = 0; y < size; y++)
    for (let x = 0; x < size; x++) {
      const o = (y * size + x) * 4;
      const t = (x + y) / (2 * size);
      const stripe = Math.abs(y - size / 2) < 3 ? 40 : 0;
      rgba[o] = Math.min(255, h1 * (1 - t) + 60 + stripe);
      rgba[o + 1] = Math.min(255, 120 + 80 * t + stripe);
      rgba[o + 2] = Math.min(255, h2 * t + 70 + stripe);
      rgba[o + 3] = 255;
    }
  return encodePng(size, size, rgba);
}

const id = (pk = true) => col('id', 'bigint unsigned', 'integer', (i) => i + 1, { pk, sqlite: 'INTEGER' });
const created = () => col('created_at', 'timestamp', 'dateTime', (i, r, n) => dt(when(i, n, r)), { nullable: true });

const SCHEMAS: Record<string, () => MockColumn[]> = {
  customers: () => [
    id(),
    col('email', 'varchar(191)', 'text', (i, r) => `${slug(nameOf(r))}${i}@example.com`),
    col('full_name', 'varchar(160)', 'text', (_i, r) => nameOf(r)),
    col('city', 'varchar(80)', 'text', (_i, r) => pick(r, CITIES), { nullable: true }),
    col('phone', 'varchar(32)', 'text', (_i, r) => (r() < 0.22 ? null : `+34 6${Math.floor(between(r, 10_000_000, 99_999_999))}`), { nullable: true }),
    col('vip', 'tinyint(1)', 'boolean', (_i, r) => (r() < 0.12 ? 1 : 0)),
    col('balance', 'decimal(12,2)', 'decimal', (_i, r) => money(r, -50, 2400)),
    col('birthday', 'date', 'date', (_i, r) => (r() < 0.04 ? '0000-00-00' : r() < 0.3 ? null : date(Date.UTC(1950, 0, 1) + Math.floor(between(r, 0, 55 * 365)) * DAY)), { nullable: true }),
    col('notes', 'text', 'text', (_i, r) =>
      r() < 0.7 ? null : r() < 0.5 ? 'Prefiere entrega por la tarde 🚚 — llamar antes.' : 'Cliente desde la tienda física.\nPidió factura a nombre de la empresa "Acme, S.L." y quiere que se le avise de las rebajas de enero.\n'.repeat(4), { nullable: true }),
    created(),
  ],
  orders: () => [
    id(),
    col('customer_id', 'bigint unsigned', 'integer', (_i, r) => Math.floor(between(r, 1, 2_000))),
    col('status', "enum('pending','paid','shipped','delivered','cancelled','refunded')", 'enum', (_i, r) => pick(r, STATUSES)),
    col('total', 'decimal(12,2)', 'decimal', (_i, r) => money(r, 4.5, 640)),
    col('currency', 'char(3)', 'text', (_i, r) => (r() < 0.9 ? 'EUR' : 'USD')),
    col('shipping', 'json', 'json', (_i, r) =>
      JSON.stringify({ city: pick(r, CITIES), carrier: pick(r, ['SEUR', 'Correos', 'MRW']), express: r() < 0.3, notes: r() < 0.2 ? 'Portal 2, "timbre roto" \\ dejar en conserjería' : null }), { nullable: true }),
    col('placed_at', 'datetime', 'dateTime', (i, r, n) => dt(when(i, n, r))),
    col('shipped_at', 'datetime', 'dateTime', (i, r, n) => (r() < 0.35 ? null : dt(when(i, n, r) + Math.floor(between(r, 1, 5)) * DAY)), { nullable: true }),
  ],
  order_items: () => [
    id(),
    col('order_id', 'bigint unsigned', 'integer', (i) => Math.floor(i / 3) + 1),
    col('product_id', 'bigint unsigned', 'integer', (_i, r) => Math.floor(between(r, 1, 400))),
    col('quantity', 'smallint unsigned', 'integer', (_i, r) => Math.floor(between(r, 1, 6))),
    col('unit_price', 'decimal(10,2)', 'decimal', (_i, r) => money(r, 2, 180)),
  ],
  products: () => [
    id(),
    col('sku', 'varchar(32)', 'text', (i) => `SKU-${String(i + 1).padStart(5, '0')}`),
    col('name', 'varchar(191)', 'text', (_i, r) => `${pick(r, PRODUCTS)} ${pick(r, ADJ)}`),
    col('price', 'decimal(30,10)', 'decimal', (_i, r) => between(r, 3, 220).toFixed(10)),
    col('stock', 'int', 'integer', (_i, r) => Math.floor(between(r, 0, 900))),
    col('attributes', 'json', 'json', (_i, r) =>
      JSON.stringify({ color: pick(r, ['azul', 'negro', 'verde', 'arena']), sizes: ['S', 'M', 'L'].slice(0, 1 + Math.floor(r() * 3)), tags: ['nuevo', 'eco', '🔥 top'].filter(() => r() < 0.5), dims: { w: Math.round(between(r, 5, 40)), h: Math.round(between(r, 5, 40)) } }), { nullable: true }),
    col('image', 'mediumblob', 'binary', (i) => (i < 48 ? photo(1_000 + i) : null), { nullable: true }),
    col('flags', 'bit(8)', 'bit', (_i, r) => Math.floor(r() * 256)),
    created(),
  ],
  payments: () => [
    id(),
    col('order_id', 'bigint unsigned', 'integer', (i) => i + 1),
    col('provider', 'varchar(32)', 'text', (_i, r) => pick(r, ['stripe', 'paypal', 'redsys', 'bizum'])),
    col('amount_cents', 'int unsigned', 'integer', (_i, r) => Math.floor(between(r, 450, 64_000))),
    col('reference', 'varchar(120)', 'text', (_i, r) => `ch_${hex(r, 24)}`),
    col('paid_at', 'timestamp', 'dateTime', (i, r, n) => (r() < 0.02 ? '0000-00-00 00:00:00' : dt(when(i, n, r))), { nullable: true }),
  ],
  audit_log: () => [
    id(),
    col('actor_id', 'bigint unsigned', 'integer', (_i, r) => (r() < 0.3 ? null : Math.floor(between(r, 1, 40))), { nullable: true }),
    col('action', 'varchar(64)', 'text', (_i, r) => pick(r, ACTIONS)),
    col('subject', 'varchar(191)', 'text', (_i, r) => `order#${Math.floor(between(r, 1, 9_000))}`),
    col('changes', 'json', 'json', (_i, r) => (r() < 0.2 ? null : JSON.stringify({ before: { status: pick(r, STATUSES) }, after: { status: pick(r, STATUSES) }, ip: `10.0.${Math.floor(r() * 255)}.${Math.floor(r() * 255)}` })), { nullable: true }),
    created(),
  ],
  sessions: () => [
    col('id', 'varchar(255)', 'text', (_i, r) => hex(r, 40), { pk: true }),
    col('user_id', 'bigint unsigned', 'integer', (_i, r) => (r() < 0.6 ? null : Math.floor(between(r, 1, 2_000))), { nullable: true }),
    col('ip_address', 'varchar(45)', 'text', (_i, r) => `192.168.${Math.floor(r() * 255)}.${Math.floor(r() * 255)}`, { nullable: true }),
    col('payload', 'longtext', 'text', (_i, r) => btoaSafe(`a:3:{s:6:"_token";s:40:"${hex(r, 40)}";s:9:"_previous";a:1:{s:3:"url";s:22:"https://shop.test/cart";}}`)),
    col('last_activity', 'int', 'integer', (i, r, n) => Math.floor(when(i, n, r) / 1000)),
  ],
  users: () => [
    id(),
    col('email', 'varchar(191)', 'text', (i, r) => `${slug(nameOf(r))}${i}@empresa.es`),
    col('password', 'varchar(255)', 'text', (_i, r) => `$2y$12$${hex(r, 53)}`),
    col('remember_token', 'varchar(100)', 'text', (_i, r) => (r() < 0.5 ? null : hex(r, 60)), { nullable: true }),
    created(),
  ],
  contacts: () => [
    id(),
    col('email', 'varchar(191)', 'text', (i, r) => `${slug(nameOf(r))}${i}@cliente.com`),
    col('full_name', 'varchar(160)', 'text', (_i, r) => nameOf(r)),
    col('owner_id', 'bigint unsigned', 'integer', (_i, r) => Math.floor(between(r, 1, 30))),
    created(),
  ],
  deals: () => [
    id(),
    col('contact_id', 'bigint unsigned', 'integer', (_i, r) => Math.floor(between(r, 1, 3_000))),
    col('stage', 'varchar(32)', 'enum', (_i, r) => pick(r, ['lead', 'qualified', 'proposal', 'won', 'lost'])),
    col('amount_cents', 'bigint unsigned', 'integer', (_i, r) => Math.floor(between(r, 50_000, 9_000_000))),
    col('closed_at', 'date', 'date', (i, r, n) => (r() < 0.5 ? null : date(when(i, n, r))), { nullable: true }),
  ],
};

function btoaSafe(text: string): string {
  return typeof btoa === 'function' ? btoa(text) : text;
}

const GENERIC = (): MockColumn[] => [
  id(),
  col('name', 'varchar(191)', 'text', (i, r) => `${pick(r, PRODUCTS).toLowerCase()}-${i + 1}`),
  col('data', 'json', 'json', (_i, r) => (r() < 0.25 ? null : JSON.stringify({ v: Math.floor(r() * 100), ok: r() < 0.8 })), { nullable: true }),
  created(),
];

const quote = (name: string) => `\`${name}\``;

export function schemaOf(table: string): MockTableSchema {
  const columns = (SCHEMAS[table] ?? GENERIC)();
  const pk = columns.filter((c) => c.primaryKey).map((c) => c.name);
  const fk = columns.find((c) => c.name.endsWith('_id') && !c.primaryKey)?.name;
  const indexes: ExplorerIndexDto[] = [
    ...(fk ? [{ name: `${table}_${fk}_index`, columns: [fk], unique: false, created: false }] : []),
    ...(columns.some((c) => c.name === 'email') ? [{ name: `${table}_email_unique`, columns: ['email'], unique: true, created: false }] : []),
  ];
  const lines = [
    ...columns.map((c) => `  ${quote(c.name)} ${c.originalType}${c.nullable ? ' DEFAULT NULL' : ' NOT NULL'}${c.primaryKey && c.kind === 'integer' ? ' AUTO_INCREMENT' : ''}`),
    `  PRIMARY KEY (${pk.map(quote).join(',')})`,
    ...indexes.map((i) => `  ${i.unique ? 'UNIQUE KEY' : 'KEY'} ${quote(i.name)} (${i.columns.map(quote).join(',')})`),
  ];
  const createSql = `CREATE TABLE ${quote(table)} (\n${lines.join(',\n')}\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci`;
  const warnings: string[] = [];
  if (columns.some((c) => c.kind === 'date' || c.kind === 'dateTime')) warnings.push('Las fechas cero (0000-00-00) se conservan como texto.');
  if (columns.some((c) => c.kind === 'decimal')) warnings.push('Los DECIMAL se guardan como TEXT para no perder precisión: usa CAST(columna AS REAL) para operar.');
  return { name: table, columns, indexes, createSql, warnings };
}

/** The SQLite DDL of a converted table (what the real converter writes). */
export function sqliteDdl(schema: MockTableSchema): string {
  const cols = schema.columns.map((c) => {
    const pkInline = c.primaryKey && schema.columns.filter((x) => x.primaryKey).length === 1 && c.sqliteType === 'INTEGER';
    return `"${c.name}"${c.sqliteType ? ` ${c.sqliteType}` : ''}${pkInline ? ' PRIMARY KEY' : ''}${c.nullable || c.primaryKey ? '' : ' NOT NULL'}`;
  });
  const pk = schema.columns.filter((c) => c.primaryKey);
  if (pk.length > 0 && !(pk.length === 1 && pk[0]?.sqliteType === 'INTEGER')) cols.push(`PRIMARY KEY (${pk.map((c) => `"${c.name}"`).join(', ')})`);
  return `CREATE TABLE "${schema.name}" (${cols.join(', ')})`;
}

/** The rows of a converted table (deterministic per version and table). */
export function* rowsOf(schema: MockTableSchema, count: number, seed: number): Generator<MockValue[]> {
  const r = createRandom(seed);
  for (let i = 0; i < count; i++) yield schema.columns.map((c) => c.make(i, r, count));
}
