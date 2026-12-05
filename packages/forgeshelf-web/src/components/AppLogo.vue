<script setup lang="ts">
/** Forgeshelf logo: packages on three shelves form an F. Same drawing as the favicon
 *  (public/favicon.svg): keep both in sync. */
withDefaults(defineProps<{ size?: number }>(), { size: 32 });
</script>

<template>
  <svg
    :width="size"
    :height="size"
    viewBox="0 0 64 64"
    role="img"
    aria-label="Forgeshelf"
    xmlns="http://www.w3.org/2000/svg"
    data-test="app-logo"
  >
    <rect width="64" height="64" rx="12" fill="#1F2933" />
    <!-- Three shelves. -->
    <rect x="9" y="22" width="46" height="3" rx="1" fill="#CBD2D9" />
    <rect x="9" y="38" width="46" height="3" rx="1" fill="#CBD2D9" />
    <rect x="9" y="54" width="46" height="3" rx="1" fill="#CBD2D9" />
    <!-- Packages forming an F. Sizes and gaps differ from one shelf to the
         next, so no edge lines up with the shelf above but the stem. -->
    <rect x="11" y="10" width="11" height="12" rx="2" fill="#38BDF8" />
    <rect x="27" y="10" width="21" height="12" rx="2" fill="#38BDF8" />
    <rect x="11" y="26" width="15" height="12" rx="2" fill="#38BDF8" />
    <rect x="29" y="26" width="8" height="12" rx="2" fill="#38BDF8" />
    <rect x="11" y="42" width="11" height="12" rx="2" fill="#38BDF8" />
  </svg>
</template>
