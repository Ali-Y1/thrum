import '@testing-library/jest-dom/vitest';
import { configure } from '@testing-library/react';

// How long `findBy…` and `waitFor` wait; a busy machine needs more than the default second.
configure({ asyncUtilTimeout: 10_000 });

// jsdom answers media queries for its 1024-pixel window since 31.3, and had no `matchMedia`
// before, which `useMedia` reads as true. The tests are written for a wide screen; a test that
// wants a narrow one stubs `matchMedia` itself.
window.matchMedia = ((query: string) => ({
  matches: true,
  media: query,
  onchange: null,
  addEventListener: () => {},
  removeEventListener: () => {},
  addListener: () => {},
  removeListener: () => {},
  dispatchEvent: () => false,
})) as unknown as typeof window.matchMedia;
