<script setup lang="ts">
import { useI18n } from 'vue-i18n';

defineProps<{ title: string; message: string; confirmLabel: string; loading?: boolean }>();
const open = defineModel<boolean>({ required: true });
const emit = defineEmits<{ confirm: [] }>();
const { t } = useI18n();
</script>

<template>
  <v-dialog v-model="open" max-width="440">
    <v-card :title="title" :text="message">
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="open = false">{{ t('common.cancel') }}</v-btn>
        <v-btn color="error" variant="tonal" :loading="loading" data-test="confirm" @click="emit('confirm')">
          {{ confirmLabel }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>
