import { existsSync } from 'node:fs';
import { fileURLToPath, URL } from 'node:url';
import vue from '@vitejs/plugin-vue';
import { searchForWorkspaceRoot } from 'vite';
import { defineConfig } from 'vitest/config';
import vuetify, { transformAssetUrls } from 'vite-plugin-vuetify';
import VueI18nPlugin from '@intlify/unplugin-vue-i18n/vite';

const apiTarget = process.env.VITE_API_PROXY_TARGET ?? 'http://localhost:8080';

/** The recipe catalog, built into the interface (src/services/catalog.ts). */
const recipesDir = fileURLToPath(new URL('../../recipes', import.meta.url));
// Without it, the glob finds nothing and the catalog is silently empty
// (a container build that forgot to copy it, for instance).
if (!existsSync(recipesDir)) throw new Error(`no recipe catalog at ${recipesDir}`);

export default defineConfig({
  plugins: [
    vue({ template: { transformAssetUrls } }),
    vuetify({ autoImport: true }),
    VueI18nPlugin({
      include: [fileURLToPath(new URL('./src/locales/**', import.meta.url))],
    }),
  ],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  optimizeDeps: {
    // vite-plugin-vuetify injects component imports while transforming
    // templates, which the dependency scanner cannot see: a pre-bundled
    // vuetify would be re-optimized (and the browser reloaded) on the first
    // visit of each lazy page. Serve it unbundled, as its README advises.
    exclude: ['vuetify'],
    entries: ['index.html', 'src/**/*.vue'],
  },
  server: {
    // The recipe catalog (`recipes/` at the repository root, read by
    // `src/services/catalog.ts`) lies outside this package: allow the whole
    // workspace, as Vite does by default, and name the folder explicitly.
    fs: { allow: [searchForWorkspaceRoot(process.cwd()), recipesDir] },
    // The backend serves the API and the package repositories: proxy both in dev.
    // Keys are path prefixes unless they start with `^`: the repository routes
    // use an anchored regex so `/s/` never swallows Vite's own `/src/` modules.
    proxy: Object.fromEntries(
      ['/api/', '/health', '^/(apt|rpm|fdroid|alpine|arch|appimage|gh|s)(/|$)'].map((path) => [
        path,
        { target: apiTarget, changeOrigin: true },
      ])
    ),
  },
  test: {
    environment: 'happy-dom',
    globals: true,
    setupFiles: ['src/vitest.setup.ts'],
    testTimeout: 15_000,
    css: true,
    server: {
      deps: {
        inline: ['vuetify'],
      },
    },
  },
});
