/// <reference types="vitest/config" />
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

// The board serves the build from THRUM_APP_DIR (docs/api.md). In development the
// API is proxied to a local board, so the app and the API share an origin as they
// do when the board serves the app.
const board = process.env.THRUM_URL ?? 'http://localhost:8080';

export default defineConfig({
  plugins: [react()],
  // Relative asset paths: the board serves the app at `/`, routes are hash routes.
  base: './',
  server: {
    port: 5173,
    proxy: { '/api': board, '/healthz': board },
  },
  test: {
    environment: 'jsdom',
    globals: false,
    setupFiles: ['./src/test/setup.ts'],
    // Generous for a busy machine: a test still fails at once on a wrong answer.
    testTimeout: 30_000,
    css: false,
  },
});
