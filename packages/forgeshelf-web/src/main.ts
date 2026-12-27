import '@fontsource-variable/inter';
import './styles/main.css';

import { createApp, watch } from 'vue';

import App from '@/App.vue';
import i18n, { applyDocumentLocale } from '@/plugins/i18n';
import { resolveLocale } from '@/store/ConfigStore';
import vuetify from '@/plugins/vuetify';
import router, { authGuard } from '@/router';
import { reloadOnChunkError } from '@/services/chunkReload';
import { bindSession } from '@/services/client';
import pinia, { useAuth, useConfig } from '@/store';

const app = createApp(App);
app.use(pinia);
app.use(vuetify);

// i18n defaults to `en` because it is created before pinia is installed.
// The first render in the right language (App.vue keeps it in sync).
const startLocale = resolveLocale(useConfig().locale, navigator.languages ?? [navigator.language]);
i18n.global.locale.value = startLocale;
applyDocumentLocale(startLocale);
app.use(i18n);

const auth = useAuth();
// Any 401 (expired or revoked session), or the end of the session, drops it
// and asks to log in again.
function sessionEnded() {
  auth.clear();
  if (!router.currentRoute.value.meta.public) {
    void router.push({ name: 'login', query: { redirect: router.currentRoute.value.fullPath } });
  }
}
bindSession(sessionEnded);
// Sign out when the session ends, even if no request notices it.
let expiry: ReturnType<typeof setTimeout> | undefined;
function watchExpiry() {
  clearTimeout(expiry);
  if (!auth.expiresAt) return;
  const left = new Date(auth.expiresAt).getTime() - Date.now();
  if (left <= 0) return sessionEnded();
  // setTimeout overflows past ~24.8 days: check again at most daily.
  expiry = setTimeout(watchExpiry, Math.min(left, 86_400_000));
}
watch(() => auth.expiresAt, watchExpiry, { immediate: true });
router.beforeEach((to) => authGuard(to, auth.isAuthenticated));
reloadOnChunkError(router);
app.use(router);

// Refresh the stored user in the background (name or role may have changed).
void auth.refresh().catch(() => {});

router
  .isReady()
  .then(() => app.mount('#app'))
  .catch((e) => console.error(e));
