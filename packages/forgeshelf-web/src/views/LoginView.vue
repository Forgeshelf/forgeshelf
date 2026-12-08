<script setup lang="ts">
import { type AuthProvider, isUnauthorizedError } from '@forgeshelf/client';
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { useRoute, useRouter } from 'vue-router';

import AppLogo from '@/components/AppLogo.vue';
import { client } from '@/services/client';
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

const providers = ref<AuthProvider[]>([]);
const adminsOnly = ref(false);
/** LDAP directory whose accounts use the password form. */
const directory = ref<string | null>(null);

/** Codes the provider callback sends back in `?error=`. */
const SSO_ERRORS = ['sso_denied', 'sso_failed', 'sso_no_account', 'sso_unavailable'];

const localLabel = computed(() => {
  if (directory.value) return t('login.orDirectory', { name: directory.value });
  return adminsOnly.value ? t('login.adminsOnly') : t('login.orPassword');
});

function providerUrl(provider: AuthProvider): string {
  return `${provider.startUrl}?redirect=${encodeURIComponent(target())}`;
}

onMounted(async () => {
  const code = route.query.error;
  if (typeof code === 'string' && SSO_ERRORS.includes(code)) error.value = t(`login.${code}`);
  if (route.query.sso === 'done') {
    // Back from the provider with a session cookie: take it up.
    loading.value = true;
    try {
      await auth.resume();
      await router.replace(target());
      return;
    } catch {
      error.value = t('login.sso_failed');
    } finally {
      loading.value = false;
    }
  }
  try {
    const answer = await client.authProviders();
    providers.value = answer.providers;
    adminsOnly.value = answer.localLogin === 'admins';
    directory.value = answer.directory ?? null;
  } catch {
    // No buttons: the password form still works.
  }
});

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
        <div v-if="providers.length" class="mb-4">
          <v-btn
            v-for="provider in providers"
            :key="provider.id"
            :href="providerUrl(provider)"
            color="accent"
            variant="flat"
            block
            size="large"
            :prepend-icon="provider.id === 'github' ? 'mdi-github' : 'mdi-login'"
            class="mb-2"
            :data-test="`provider-${provider.id}`"
          >
            {{ t('login.with', { name: provider.name }) }}
          </v-btn>
          <div class="d-flex align-center ga-2 text-medium-emphasis text-body-2 mt-4">
            <v-divider />
            <span class="text-no-wrap" data-test="local-label">{{ localLabel }}</span>
            <v-divider />
          </div>
        </div>
        <p v-if="directory && !providers.length" class="text-body-2 text-medium-emphasis mb-4" data-test="directory-hint">
          {{ t('login.directoryHint', { name: directory }) }}
        </p>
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
            :color="providers.length ? undefined : 'accent'"
            :variant="providers.length ? 'tonal' : 'elevated'"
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
