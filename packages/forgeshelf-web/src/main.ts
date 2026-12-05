import '@fontsource-variable/inter';
import './styles/main.css';

import { createApp } from 'vue';

import App from '@/App.vue';
import i18n from '@/plugins/i18n';
import vuetify from '@/plugins/vuetify';
import router from '@/router';
import pinia, { useConfig } from '@/store';

const app = createApp(App);
app.use(pinia);
app.use(vuetify);

// i18n defaults to `en` because it is created before pinia is installed.
i18n.global.locale.value = useConfig().locale;
app.use(i18n);
app.use(router);

router
  .isReady()
  .then(() => app.mount('#app'))
  .catch((e) => console.error(e));
