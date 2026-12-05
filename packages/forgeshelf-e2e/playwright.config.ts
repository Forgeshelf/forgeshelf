import { fileURLToPath } from 'node:url';
import { defineConfig } from '@playwright/test';

import { API_PORT, WEB_PORT } from './fixtures/env';

const root = fileURLToPath(new URL('../..', import.meta.url));

// The backend web server (cargo run -p shelf-http, /health) joins this list
// once the Actix server exists (task 0.5).
export default defineConfig({
  testDir: './tests',
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  reporter: process.env.CI ? [['list'], ['html', { open: 'never' }]] : 'list',
  timeout: 60_000,
  expect: { timeout: 10_000 },
  use: {
    baseURL: `http://127.0.0.1:${WEB_PORT}`,
    // The Nix browser bundle ships the full Chromium only (no headless shell).
    channel: 'chromium',
    testIdAttribute: 'data-test',
    locale: 'en-US',
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
  },
  webServer: [
    {
      command: `bun run --filter @forgeshelf/web dev --host 127.0.0.1 --port ${WEB_PORT} --strictPort`,
      cwd: root,
      url: `http://127.0.0.1:${WEB_PORT}`,
      env: { VITE_API_PROXY_TARGET: `http://127.0.0.1:${API_PORT}` },
      timeout: 120_000,
      reuseExistingServer: !process.env.CI,
    },
  ],
});
