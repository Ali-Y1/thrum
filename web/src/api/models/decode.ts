export type Json = Record<string, unknown>;

export class FormatError extends Error {}

// ---- Decoding helpers -------------------------------------------------------

export function missing(key: string, type: string): never {
  throw new FormatError(`${type}: missing or invalid "${key}"`);
}

export const isObj = (v: unknown): v is Json => typeof v === 'object' && v !== null && !Array.isArray(v);

export function str(j: Json, key: string, type: string): string {
  const v = j[key];
  return typeof v === 'string' ? v : missing(key, type);
}

export function strOrNull(j: Json, key: string): string | null {
  const v = j[key];
  return typeof v === 'string' ? v : null;
}

export function int(j: Json, key: string, type: string): number {
  const v = j[key];
  return typeof v === 'number' ? Math.trunc(v) : missing(key, type);
}

export function intOrNull(j: Json, key: string): number | null {
  const v = j[key];
  return typeof v === 'number' ? Math.trunc(v) : null;
}

export function numOrNull(j: Json, key: string): number | null {
  const v = j[key];
  return typeof v === 'number' ? v : null;
}

export function bool(j: Json, key: string, fallback = false): boolean {
  const v = j[key];
  return typeof v === 'boolean' ? v : fallback;
}

export function boolOrNull(j: Json, key: string): boolean | null {
  const v = j[key];
  return typeof v === 'boolean' ? v : null;
}

function parseTime(v: unknown): Date | null {
  if (typeof v !== 'string') return null;
  const t = new Date(v);
  return Number.isNaN(t.getTime()) ? null : t;
}

export function time(j: Json, key: string, type: string): Date {
  return parseTime(j[key]) ?? missing(key, type);
}

export function timeOrNull(j: Json, key: string): Date | null {
  return parseTime(j[key]);
}

export function obj(j: Json, key: string, type: string): Json {
  const v = j[key];
  return isObj(v) ? v : missing(key, type);
}

export function objOrNull(j: Json, key: string): Json | null {
  const v = j[key];
  return isObj(v) ? v : null;
}

export function list<T>(j: Json, key: string, decode: (e: Json) => T): T[] {
  const v = j[key];
  if (!Array.isArray(v)) return [];
  return v.filter(isObj).map(decode);
}

export function strings(j: Json, key: string): string[] {
  const v = j[key];
  if (!Array.isArray(v)) return [];
  return v.map((e) => String(e));
}

export function stringMap(j: Json, key: string): Record<string, string> {
  const v = j[key];
  if (!isObj(v)) return {};
  return Object.fromEntries(Object.entries(v).map(([k, e]) => [k, String(e)]));
}

/** Decodes a JSON array of objects. */
export function decodeList<T>(json: unknown, decode: (e: Json) => T): T[] {
  if (!Array.isArray(json)) throw new FormatError('expected a JSON array');
  return json.filter(isObj).map(decode);
}
