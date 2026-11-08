import { afterEach, describe, expect, it, vi } from 'vitest';
import { idleAfterMs, isIdle, trackInput } from './idle';

let stop: () => void = () => {};

/** Watches a fresh target from an input now: the clock is module state, shared between tests. */
function watching(): EventTarget {
  vi.useFakeTimers();
  const target = new EventTarget();
  stop = trackInput(target);
  target.dispatchEvent(new Event('keydown'));
  return target;
}

afterEach(() => {
  stop();
  vi.useRealTimers();
});

describe('whether anyone is at the app', () => {
  it('turns idle at sixty seconds without input, not before', () => {
    watching();
    expect(idleAfterMs).toBe(60_000);
    vi.advanceTimersByTime(59_999);
    expect(isIdle()).toBe(false);
    vi.advanceTimersByTime(1);
    expect(isIdle()).toBe(true);
  });

  it.each(['pointerdown', 'pointermove', 'wheel', 'keydown', 'touchstart'])('%s counts as input', (name) => {
    const target = watching();
    vi.advanceTimersByTime(idleAfterMs);
    expect(isIdle()).toBe(true);
    target.dispatchEvent(new Event(name));
    expect(isIdle()).toBe(false);
  });

  it('listens passively, with one function, and in the capture phase', () => {
    const target = new EventTarget();
    const add = vi.spyOn(target, 'addEventListener');
    stop = trackInput(target);
    const handlers = new Set(add.mock.calls.map((call) => call[1]));
    expect(handlers.size).toBe(1);
    for (const call of add.mock.calls) expect(call[2]).toEqual({ passive: true, capture: true });
  });

  it('stops counting once told to', () => {
    const target = watching();
    stop();
    vi.advanceTimersByTime(idleAfterMs);
    target.dispatchEvent(new Event('keydown'));
    expect(isIdle()).toBe(true);
  });
});
