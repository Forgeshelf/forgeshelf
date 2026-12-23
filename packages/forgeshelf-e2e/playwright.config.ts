import { fileURLToPath } from 'node:url';
import { defineConfig } from '@playwright/test';

import { ADMIN_PASSWORD, ADMIN_USERNAME, API_PORT, WEB_PORT } from './fixtures/env';

const root = fileURLToPath(new URL('../..', import.meta.url));
const database = `${root}target/e2e/forgeshelf-e2e.db`;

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
      command: `mkdir -p ${root}target/e2e && rm -f ${database}* && cargo run -q -p shelf-http`,
      cwd: root,
      url: `http://127.0.0.1:${API_PORT}/health`,
      env: {
        BIND_ADDR: `127.0.0.1:${API_PORT}`,
        FORGESHELF_DEV_MODE: '1',
        DATABASE_URL: `sqlite://${database}?mode=rwc`,
        FORGESHELF_STORAGE_PATH: `${root}target/e2e/cache`,
        FORGESHELF_ADMIN_USERNAME: ADMIN_USERNAME,
        FORGESHELF_ADMIN_PASSWORD: ADMIN_PASSWORD,
        // Never reach the real GitHub from the e2e suite.
        FORGESHELF_POLLING: '0',
        // The webhook test posts to the backend itself.
        FORGESHELF_NOTIFY_ALLOWED_HOSTS: '127.0.0.1',
        RUST_LOG: 'warn',
      },
      // The first run compiles the backend.
      timeout: 600_000,
      reuseExistingServer: !process.env.CI,
    },
    {
      command: `bun run --filter @forgeshelf/web dev --host 127.0.0.1 --port ${WEB_PORT} --strictPort`,
      cwd: root,
      url: `http://127.0.0.1:${WEB_PORT}`,
      env: { VITE_API_PROXY_TARGET: `http://127.0.0.1:${API_PORT}` },
      // In CI, Vite's log tells whether a dependency optimized late
      // reloaded the open pages.
      stdout: process.env.CI ? 'pipe' : 'ignore',
      timeout: 120_000,
      reuseExistingServer: !process.env.CI,
    },
  ],
});
