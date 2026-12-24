import { describe, expect, it } from 'vitest';
import {
  fileTitle,
  formatAge,
  formatBytes,
  formatCount,
  formatDuration,
  formatHours,
  formatUsd,
  formatWait,
  pullRequestLabel,
} from './format';
import { mediaTypeOf, refusal } from './files';

describe('formatting', () => {
  it('reads what a picture shows from its file name: the step, then the words', () => {
    expect(fileTitle('02-refund-saved.png')).toBe('Step 2 · Refund saved');
    expect(fileTitle('08a-ticket-form-draft-refund-notice.jpg')).toBe('Step 8a · Ticket form draft refund notice');
    expect(fileTitle('06-C-menu-final.png')).toBe('Step 6 · C menu final');
    expect(fileTitle('01b_add_line.PNG')).toBe('Step 1b · Add line');
    // No step: the name as words.
    expect(fileTitle('x-02-ticket-001-sale.jpg')).toBe('X 02 ticket 001 sale');
    expect(fileTitle('statement.webp')).toBe('Statement');
    // A date is no step, and a name that is only a number stays as it is.
    expect(fileTitle('2026-11-25-report.png')).toBe('2026 11 25 report');
    expect(fileTitle('07.png')).toBe('07');
  });

  it('shows micro-dollars as dollars, with integer arithmetic', () => {
    expect(formatUsd(310000)).toBe('$0.31');
    expect(formatUsd(0)).toBe('$0.00');
    expect(formatUsd(1500000)).toBe('$1.50');
    expect(formatUsd(12345)).toBe('$0.0123');
    expect(formatUsd(1234567)).toBe('$1.2346');
    expect(formatUsd(50000000)).toBe('$50.00');
    expect(formatUsd(-310000)).toBe('-$0.31');
  });

  it('says a wait in words, rounded up so it is never too short', () => {
    expect(formatWait(1)).toBe('1 second');
    expect(formatWait(30)).toBe('30 seconds');
    expect(formatWait(60)).toBe('1 minute');
    expect(formatWait(61)).toBe('2 minutes');
    expect(formatWait(3600)).toBe('1 hour');
    expect(formatWait(3601)).toBe('2 hours');
  });

  it('says how long ago a decision was asked', () => {
    const now = new Date('2026-10-21T12:00:00Z');
    expect(formatAge(new Date('2026-10-21T11:59:30Z'), now)).toBe('just now');
    expect(formatAge(new Date('2026-10-21T11:55:00Z'), now)).toBe('5 min ago');
    expect(formatAge(new Date('2026-10-21T09:00:00Z'), now)).toBe('3 h ago');
    expect(formatAge(new Date('2026-10-20T11:00:00Z'), now)).toBe('1 day ago');
    expect(formatAge(new Date('2026-10-18T12:00:00Z'), now)).toBe('3 days ago');
  });

  it('shows hours, durations, counts and sizes', () => {
    expect(formatHours(null)).toBe('—');
    expect(formatHours(0.5)).toBe('30 min');
    expect(formatHours(3.5)).toBe('3.5 h');
    expect(formatHours(72)).toBe('3.0 d');
    expect(formatDuration(42)).toBe('42 s');
    expect(formatDuration(185)).toBe('3 min 5 s');
    expect(formatDuration(7800)).toBe('2 h 10 min');
    expect(formatCount(1234567)).toBe('1 234 567');
    expect(formatCount(12)).toBe('12');
    expect(formatBytes(512)).toBe('512 B');
    expect(formatBytes(2048)).toBe('2 KB');
    expect(formatBytes(3 * 1024 * 1024)).toBe('3.0 MB');
  });

  it('names a pull request by its number', () => {
    expect(pullRequestLabel('https://github.com/o/r/pull/318')).toBe('#318');
    expect(pullRequestLabel('https://example.com/x')).toBe('PR');
  });
});

describe('attachments', () => {
  it('takes pictures, PDFs and plain text, up to 20 MB', () => {
    expect(mediaTypeOf('shot.PNG')).toBe('image/png');
    expect(mediaTypeOf('notes.txt')).toBe('text/plain');
    expect(mediaTypeOf('page.html')).toBeNull();
    expect(mediaTypeOf('noext')).toBeNull();
    const ok = { name: 'a.png', mediaType: 'image/png', blob: new Blob(['x']) };
    expect(refusal(ok)).toBeNull();
    expect(refusal({ ...ok, name: 'a.svg', mediaType: 'image/svg+xml' })).toBe(
      'a.svg cannot be attached: pictures, PDFs and plain text can.',
    );
    const big = { ...ok, blob: { size: 21 * 1024 * 1024 } as Blob };
    expect(refusal(big)).toBe('a.png is over 20.0 MB.');
  });
});
