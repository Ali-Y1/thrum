// Whether a person is at the app. A request made while nobody is carries `X-Thrum-Idle: 1`, so
// background reads and long polls do not keep a session alive (docs/api.md).

export const idleAfterMs = 60_000;

// The clock starts at load: opening the app is someone being there.
let lastInput = Date.now();

const noteInput = (): void => {
  lastInput = Date.now();
};

const inputEvents = ['pointerdown', 'pointermove', 'wheel', 'keydown', 'touchstart'];

/**
 * Starts watching [target] with one passive listener. In the capture phase, so a screen
 * that stops an event cannot hide it. Returns how to stop.
 */
export function trackInput(target: EventTarget = window): () => void {
  const options = { passive: true, capture: true };
  for (const name of inputEvents) target.addEventListener(name, noteInput, options);
  return () => {
    for (const name of inputEvents) target.removeEventListener(name, noteInput, options);
  };
}

/** True when there has been no input for [idleAfterMs]. */
export const isIdle = (now: number = Date.now()): boolean => now - lastInput >= idleAfterMs;
