import { createPinia, type Pinia } from 'pinia';
import piniaPluginPersistedstate from 'pinia-plugin-persistedstate';

import useAuth from '@/store/AuthStore';
import useConfig from '@/store/ConfigStore';

const pinia: Pinia = createPinia();
pinia.use(piniaPluginPersistedstate);

export default pinia;

export { useAuth, useConfig };
