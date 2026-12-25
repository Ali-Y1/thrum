// Formatting.

/**
 * Micro-dollars as dollars with two to four decimals: 310000 → `$0.31`,
 * 12345 → `$0.0123`. Integer arithmetic only.
 */
export function formatUsd(micros: number): string {
  const negative = micros < 0;
  const abs = Math.abs(micros);
  const tenThousandths = Math.floor((abs + 50) / 100);
  const dollars = Math.floor(tenThousandths / 10000);
  let fraction = String(tenThousandths % 10000).padStart(4, '0');
  while (fraction.length > 2 && fraction.endsWith('0')) fraction = fraction.slice(0, -1);
  return `${negative ? '-' : ''}$${dollars}.${fraction}`;
}

const two = (n: number) => String(n).padStart(2, '0');

/** Local time as `2026-10-17 09:00`. */
export function formatTime(t: Date): string {
  return (
    `${t.getFullYear()}-${two(t.getMonth() + 1)}-${two(t.getDate())} ` +
    `${two(t.getHours())}:${two(t.getMinutes())}`
  );
}

/** How long ago [t] was: `just now`, `5 min ago`, `3 h ago`, `2 days ago`. */
export function formatAge(t: Date, now: Date = new Date()): string {
  const minutes = Math.floor((now.getTime() - t.getTime()) / 60_000);
  if (minutes < 1) return 'just now';
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} h ago`;
  const days = Math.floor(hours / 24);
  return `${days} day${days === 1 ? '' : 's'} ago`;
}

/** A wait in words, rounded up: `30 seconds`, `2 minutes`, `1 hour`. */
export function formatWait(seconds: number): string {
  const plural = (n: number, unit: string) => `${n} ${unit}${n === 1 ? '' : 's'}`;
  if (seconds < 60) return plural(Math.max(seconds, 1), 'second');
  const minutes = Math.ceil(seconds / 60);
  return minutes < 60 ? plural(minutes, 'minute') : plural(Math.ceil(minutes / 60), 'hour');
}

/** Seconds as `42 s`, `3 min 5 s`, `2 h 10 min`. */
export function formatDuration(seconds: number): string {
  const s = Math.trunc(seconds);
  if (s < 60) return `${s} s`;
  const minutes = Math.floor(s / 60);
  if (minutes < 60) return `${minutes} min ${s % 60} s`;
  return `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** 1234567 → `1 234 567`. */
export function formatCount(n: number): string {
  const s = String(n);
  let out = '';
  for (let i = 0; i < s.length; i++) {
    if (i > 0 && (s.length - i) % 3 === 0) out += ' ';
    out += s[i];
  }
  return out;
}

/** Hours as a short duration: `40 min`, `3.5 h`, `2.1 d`. */
export function formatHours(hours: number | null): string {
  if (hours == null) return '—';
  if (hours < 1) return `${Math.round(hours * 60)} min`;
  if (hours < 48) return `${hours.toFixed(1)} h`;
  return `${(hours / 24).toFixed(1)} d`;
}

const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** A week's start as `14 Oct`. */
export const formatWeek = (d: Date): string => `${d.getDate()} ${months[d.getMonth()]}`;

/** `#318` for a GitHub pull request's URL, else `PR`. */
export function pullRequestLabel(url: string): string {
  const n = /\/pull\/(\d+)/.exec(url)?.[1];
  return n == null ? 'PR' : `#${n}`;
}

const days = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];

/** Local time of day as `09:05`. */
export const formatClock = (t: Date): string => `${two(t.getHours())}:${two(t.getMinutes())}`;

const startOfDay = (t: Date): number => new Date(t.getFullYear(), t.getMonth(), t.getDate()).getTime();

/** Whole local days from [t] to [now]: 0 today, 1 yesterday. */
export const daysAgo = (t: Date, now: Date = new Date()): number =>
  Math.round((startOfDay(now) - startOfDay(t)) / 86_400_000);

/** A day as a chat separates them: `Today`, `Yesterday`, `Mon 27 Oct`, `27 Oct 2025`. */
export function formatDay(t: Date, now: Date = new Date()): string {
  const ago = daysAgo(t, now);
  if (ago === 0) return 'Today';
  if (ago === 1) return 'Yesterday';
  if (t.getFullYear() !== now.getFullYear()) return `${t.getDate()} ${months[t.getMonth()]} ${t.getFullYear()}`;
  return `${days[t.getDay()]} ${t.getDate()} ${months[t.getMonth()]}`;
}

/** A list row's age: `now`, `5 min`, `3 h`, `Yesterday`, `Mon`, `27 Oct`. */
export function formatShortAge(t: Date, now: Date = new Date()): string {
  const minutes = Math.floor((now.getTime() - t.getTime()) / 60_000);
  if (minutes < 1) return 'now';
  if (minutes < 60) return `${minutes} min`;
  const ago = daysAgo(t, now);
  if (ago === 0) return `${Math.floor(minutes / 60)} h`;
  if (ago === 1) return 'Yesterday';
  if (ago < 7) return days[t.getDay()]!;
  return formatWeek(t);
}

/**
 * What a picture's file name says it shows. Verify names a screenshot by its step's
 * number and what it shows, so `02-refund-saved.png` reads `Step 2 · Refund saved` and
 * `08a-draft-notice.jpg` `Step 8a · Draft notice`; a name without a step is read as words.
 */
export function fileTitle(name: string): string {
  const stem = name.replace(/\.[a-z0-9]+$/i, '');
  const step = /^(\d{1,3})([a-z]?)[-_ ]+(.+)$/i.exec(stem);
  const words = (step ? step[3]! : stem).replace(/[-_]+/g, ' ').trim();
  const text = words ? words.charAt(0).toUpperCase() + words.slice(1) : name;
  return step ? `Step ${Number(step[1])}${step[2]!.toLowerCase()} · ${text}` : text;
}

/** How long until [t]: `in 5 min`, `in 23 h`, `in 2 days`; `now` once it is past. */
export function formatUntil(t: Date, now: Date = new Date()): string {
  const minutes = Math.floor((t.getTime() - now.getTime()) / 60_000);
  if (minutes < 1) return 'now';
  if (minutes < 60) return `in ${minutes} min`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `in ${hours} h`;
  const d = Math.floor(hours / 24);
  return `in ${d} days`;
}
