<script setup lang="ts">
import { isUnauthorizedError } from '@forgeshelf/client';
import { ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { useRoute, useRouter } from 'vue-router';

import AppLogo from '@/components/AppLogo.vue';
import { useAuth } from '@/store';

const { t } = useI18n();
const auth = useAuth();
const route = useRoute();
const router = useRouter();

const username = ref('');
const password = ref('');
const showPassword = ref(false);
const loading = ref(false);
const error = ref<string | null>(null);

/** Only same-app paths: never redirect to another site after login. */
function target(): string {
  const redirect = route.query.redirect;
  return typeof redirect === 'string' && redirect.startsWith('/') && !redirect.startsWith('//')
    ? redirect
    : '/';
}

async function submit() {
  if (!username.value || !password.value) return;
  loading.value = true;
  error.value = null;
  try {
    await auth.login(username.value.trim(), password.value);
    await router.replace(target());
  } catch (e) {
    error.value = isUnauthorizedError(e) ? t('login.invalid') : t('login.failed');
  } finally {
    loading.value = false;
  }
}
</script>

<template>
  <v-main class="d-flex align-center justify-center">
    <v-card width="380" class="pa-2" variant="flat" border>
      <v-card-item class="text-center">
        <AppLogo :size="56" class="mb-2" />
        <v-card-title class="text-h5">{{ t('app.name') }}</v-card-title>
        <v-card-subtitle>{{ t('login.subtitle') }}</v-card-subtitle>
      </v-card-item>
      <v-card-text>
        <v-form @submit.prevent="submit">
          <v-text-field
            v-model="username"
            :label="t('login.username')"
            prepend-inner-icon="mdi-account"
            autocomplete="username"
            autofocus
            variant="outlined"
            density="comfortable"
          />
          <v-text-field
            v-model="password"
            :label="t('login.password')"
            prepend-inner-icon="mdi-lock"
            :type="showPassword ? 'text' : 'password'"
            :append-inner-icon="showPassword ? 'mdi-eye-off' : 'mdi-eye'"
            autocomplete="current-password"
            variant="outlined"
            density="comfortable"
            @click:append-inner="showPassword = !showPassword"
          />
          <v-alert
            v-if="error"
            type="error"
            variant="tonal"
            density="compact"
            class="mb-4"
            data-test="login-error"
          >
            {{ error }}
          </v-alert>
          <v-btn
            type="submit"
            color="accent"
            block
            size="large"
            :loading="loading"
            :disabled="!username || !password"
          >
            {{ t('login.submit') }}
          </v-btn>
        </v-form>
      </v-card-text>
    </v-card>
  </v-main>
</template>
