import '@fontsource-variable/inter';
import './styles/main.css';

import { createApp } from 'vue';

import App from '@/App.vue';
import i18n, { applyDocumentLocale } from '@/plugins/i18n';
import vuetify from '@/plugins/vuetify';
import router, { authGuard } from '@/router';
import { bindSession } from '@/services/client';
import pinia, { useAuth, useConfig } from '@/store';

const app = createApp(App);
app.use(pinia);
app.use(vuetify);

// i18n defaults to `en` because it is created before pinia is installed.
i18n.global.locale.value = useConfig().locale;
applyDocumentLocale(useConfig().locale);
app.use(i18n);

const auth = useAuth();
// Any 401 (expired or revoked session) drops the session and asks to log in.
bindSession(
  () => auth.token,
  () => {
    auth.logout();
    if (!router.currentRoute.value.meta.public) {
      void router.push({ name: 'login', query: { redirect: router.currentRoute.value.fullPath } });
    }
  }
);
router.beforeEach((to) => authGuard(to, auth.isAuthenticated));
app.use(router);

// Refresh the stored user in the background (name or role may have changed).
void auth.refresh().catch(() => {});

router
  .isReady()
  .then(() => app.mount('#app'))
  .catch((e) => console.error(e));
