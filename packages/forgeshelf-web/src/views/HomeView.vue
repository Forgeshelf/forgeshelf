<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import { client } from '@/services/client';

const { t } = useI18n();

type ApiState = { kind: 'checking' } | { kind: 'up'; version: string } | { kind: 'down' };
const api = ref<ApiState>({ kind: 'checking' });

onMounted(async () => {
  try {
    const health = await client.health();
    api.value = { kind: 'up', version: health.version };
  } catch {
    api.value = { kind: 'down' };
  }
});
</script>

<template>
  <h1 class="text-h4 mb-2">{{ t('home.title') }}</h1>
  <p class="text-body-1 text-medium-emphasis mb-6">{{ t('home.intro') }}</p>

  <v-card max-width="420" variant="outlined">
    <v-card-item>
      <v-card-subtitle>{{ t('home.apiStatus') }}</v-card-subtitle>
      <v-card-title data-test="api-status">
        <v-chip v-if="api.kind === 'up'" color="success" prepend-icon="mdi-check-circle">
          {{ t('home.apiUp', { version: api.version }) }}
        </v-chip>
        <v-chip v-else-if="api.kind === 'down'" color="error" prepend-icon="mdi-alert-circle">
          {{ t('home.apiDown') }}
        </v-chip>
        <v-chip v-else prepend-icon="mdi-timer-sand">{{ t('home.apiChecking') }}</v-chip>
      </v-card-title>
    </v-card-item>
  </v-card>
</template>
