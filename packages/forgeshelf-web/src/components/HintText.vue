<script setup lang="ts">
/** Text with a hint shown on hover and on keyboard focus (a `title`
 *  attribute is mouse-only). */
defineProps<{ text: string; hint: string }>();
</script>

<template>
  <v-tooltip :text="hint" location="top">
    <template #activator="{ props }">
      <span v-bind="props" tabindex="0" class="hint-text" :aria-label="`${text} (${hint})`">{{ text }}</span>
    </template>
  </v-tooltip>
</template>

<style scoped>
.hint-text {
  text-decoration: underline dotted;
  text-underline-offset: 3px;
  cursor: help;
}
</style>
