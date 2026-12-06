<script setup lang="ts">
import type { Shelf, ShelfChannel, SigningKey } from '@forgeshelf/client';
import { onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import ConfirmDialog from '@/components/ConfirmDialog.vue';
import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { relativeTime } from '@/services/format';
import { useAuth } from '@/store';

const { t, locale } = useI18n();

const shelves = ref<Shelf[]>([]);
const signingKey = ref<SigningKey | null>(null);
const loading = ref(true);
const loadError = ref<string | null>(null);
const snackbar = ref({ show: false, text: '', color: 'success' });
const auth = useAuth();

const toToggle = ref<Shelf | null>(null);
const confirmOpen = ref(false);
const toggling = ref(false);

function askToggle(shelf: Shelf) {
  toToggle.value = shelf;
  confirmOpen.value = true;
}

async function toggleVisibility() {
  const shelf = toToggle.value;
  if (!shelf) return;
  toggling.value = true;
  const visibility = shelf.visibility === 'public' ? 'private' : 'public';
  try {
    const updated = await client.setShelfVisibility(shelf.id, visibility);
    shelves.value = shelves.value.map((s) => (s.id === updated.id ? updated : s));
    snackbar.value = { show: true, text: t(`repositories.nowVisibility.${visibility}`), color: 'success' };
    confirmOpen.value = false;
  } catch (e) {
    snackbar.value = { show: true, text: errorMessage(e, t), color: 'error' };
  } finally {
    toggling.value = false;
  }
}

const FORMATS: Record<Shelf['format'], { title: string; icon: string; color: string; ext: string }> = {
  apt: { title: 'APT', icon: 'mdi-debian', color: 'error', ext: '.deb' },
  rpm: { title: 'RPM', icon: 'mdi-fedora', color: 'info', ext: '.rpm' },
  fdroid: { title: 'F-Droid', icon: 'mdi-android', color: 'success', ext: '.apk' },
};

async function load() {
  loading.value = true;
  loadError.value = null;
  try {
    [shelves.value, signingKey.value] = await Promise.all([client.listShelves(), client.getSigningKey()]);
  } catch (e) {
    loadError.value = errorMessage(e, t);
  } finally {
    loading.value = false;
  }
}
onMounted(load);

/** `ABCD EF01 …`, as gpg prints it. */
function groupFingerprint(fingerprint: string): string {
  return fingerprint.replace(/(.{4})/g, '$1 ').trim();
}

async function copy(text: string) {
  await navigator.clipboard.writeText(text);
  snackbar.value = { show: true, text: t('repositories.copied'), color: 'success' };
}

/** Where clients point: the shelf root for APT (the channel is the suite),
 * the channel directory for RPM. */
function repositoryUrl(shelf: Shelf, channel: 'stable' | 'prerelease'): string {
  const root = shelf.slug === 'default' ? `/${shelf.format}` : `/s/${shelf.slug}/${shelf.format}`;
  return `${window.location.origin}${root}${shelf.format === 'rpm' ? `/${channel}` : ''}`;
}

function channelLabel(channel: ShelfChannel): string {
  return t('repositories.packages', channel.packages);
}
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mb-2">
    <h1 class="text-h4">{{ t('repositories.title') }}</h1>
  </div>
  <p class="text-medium-emphasis mb-6">{{ t('repositories.intro') }}</p>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4" data-test="load-error">{{ loadError }}</v-alert>
  <v-progress-linear v-if="loading" indeterminate color="accent" class="mb-4" />

  <v-row v-if="!loading && !loadError">
    <v-col v-for="shelf in shelves" :key="shelf.id" cols="12" md="4">
      <v-card variant="outlined" height="100%" :data-test="`shelf-${shelf.format}`">
        <v-card-item>
          <template #prepend>
            <v-avatar :color="FORMATS[shelf.format].color" variant="tonal" rounded="lg">
              <v-icon :icon="FORMATS[shelf.format].icon" />
            </v-avatar>
          </template>
          <v-card-title>{{ FORMATS[shelf.format].title }}</v-card-title>
          <v-card-subtitle>{{ shelf.name }} · {{ FORMATS[shelf.format].ext }}</v-card-subtitle>
          <template #append>
            <v-chip
              size="small"
              variant="tonal"
              :color="shelf.visibility === 'public' ? 'success' : 'warning'"
              :prepend-icon="shelf.visibility === 'public' ? 'mdi-earth' : 'mdi-lock'"
            >
              {{ t(`repositories.visibility.${shelf.visibility}`) }}
            </v-chip>
          </template>
        </v-card-item>

        <v-card-text>
          <template v-if="shelf.format === 'fdroid'">
            <div class="text-body-2 text-medium-emphasis">{{ t('repositories.fdroidLater') }}</div>
          </template>
          <template v-else>
            <div class="text-overline">{{ t('repositories.channels') }}</div>
            <v-table density="compact" class="mb-3" data-test="channels">
              <tbody>
                <tr v-for="name in ['stable', 'prerelease'] as const" :key="name">
                  <td>
                    <div>{{ t(`repositories.channel.${name}`) }}</div>
                    <div class="d-flex align-center">
                      <code class="text-caption" :data-test="`url-${name}`">{{ repositoryUrl(shelf, name) }}</code>
                      <v-btn
                        icon="mdi-content-copy"
                        size="x-small"
                        variant="text"
                        :aria-label="t('repositories.copyUrl')"
                        @click="copy(repositoryUrl(shelf, name))"
                      />
                    </div>
                  </td>
                  <td class="text-end">{{ channelLabel(shelf.channels[name]) }}</td>
                  <td class="text-caption text-medium-emphasis" :data-test="`published-${name}`">
                    <span
                      v-if="shelf.channels[name].published"
                      :title="new Date(shelf.channels[name].published!.publishedAt).toLocaleString(locale)"
                    >
                      {{ t('repositories.published', { when: relativeTime(shelf.channels[name].published!.publishedAt, locale) }) }}
                    </span>
                    <span v-else>{{ t('repositories.notPublished') }}</span>
                  </td>
                  <td class="text-end">
                    <v-chip
                      v-if="shelf.channels[name].pending"
                      size="x-small"
                      variant="tonal"
                      prepend-icon="mdi-timer-sand"
                      :title="t('repositories.pendingHint')"
                    >
                      {{ t('repositories.pending', { n: shelf.channels[name].pending }) }}
                    </v-chip>
                    <v-chip
                      v-if="shelf.channels[name].invalid"
                      size="x-small"
                      variant="tonal"
                      color="error"
                      class="ms-1"
                      :title="t('repositories.invalidHint')"
                    >
                      {{ t('repositories.invalid', shelf.channels[name].invalid) }}
                    </v-chip>
                  </td>
                </tr>
              </tbody>
            </v-table>
          </template>

          <div class="text-overline">{{ t('repositories.sources') }}</div>
          <div v-if="shelf.sources.length" class="d-flex flex-wrap ga-1" data-test="shelf-sources">
            <v-chip
              v-for="s in shelf.sources"
              :key="s.id"
              size="small"
              variant="outlined"
              :to="{ name: 'source', params: { id: s.id } }"
              :class="{ 'text-disabled': !s.enabled }"
              prepend-icon="mdi-github"
            >
              {{ s.owner }}/{{ s.repo }}
            </v-chip>
          </div>
          <div v-else class="text-body-2 text-medium-emphasis" data-test="no-sources">
            {{ t('repositories.noSources', { ext: FORMATS[shelf.format].ext }) }}
            <router-link :to="{ name: 'sources' }">{{ t('repositories.addSource') }}</router-link>
          </div>
        </v-card-text>
        <v-card-actions v-if="auth.canAdminShelf(shelf.id) && shelf.format !== 'fdroid'">
          <v-btn
            variant="text"
            size="small"
            :prepend-icon="shelf.visibility === 'public' ? 'mdi-lock' : 'mdi-earth'"
            data-test="toggle-visibility"
            @click="askToggle(shelf)"
          >
            {{ t(shelf.visibility === 'public' ? 'repositories.makePrivate' : 'repositories.makePublic') }}
          </v-btn>
        </v-card-actions>
      </v-card>
    </v-col>

    <v-col v-if="signingKey" cols="12">
      <v-card variant="outlined" data-test="signing-key">
        <v-card-item prepend-icon="mdi-key-variant">
          <v-card-title>{{ t('repositories.signingKey') }}</v-card-title>
          <v-card-subtitle>
            {{ signingKey.algorithm }} ·
            {{ t('repositories.createdOn', { date: new Date(signingKey.createdAt).toLocaleDateString(locale) }) }}
          </v-card-subtitle>
        </v-card-item>
        <v-card-text>
          <p class="text-body-2 text-medium-emphasis mb-2">{{ t('repositories.signingKeyHint') }}</p>
          <div class="d-flex align-center flex-wrap ga-2">
            <code class="text-body-2" data-test="fingerprint">{{ groupFingerprint(signingKey.fingerprint) }}</code>
            <v-btn
              icon="mdi-content-copy"
              size="small"
              variant="text"
              :aria-label="t('repositories.copyFingerprint')"
              @click="copy(signingKey.fingerprint)"
            />
            <v-spacer />
            <v-btn variant="tonal" prepend-icon="mdi-download" href="/apt/public.key" download="forgeshelf.asc">
              {{ t('repositories.downloadKey') }}
            </v-btn>
          </div>
        </v-card-text>
      </v-card>
    </v-col>
  </v-row>

  <ConfirmDialog
    v-model="confirmOpen"
    :title="t(toToggle?.visibility === 'public' ? 'repositories.makePrivate' : 'repositories.makePublic')"
    :message="t(toToggle?.visibility === 'public' ? 'repositories.privateWarning' : 'repositories.publicWarning')"
    :confirm-label="t('repositories.confirmVisibility')"
    :loading="toggling"
    @confirm="toggleVisibility"
  />

  <v-snackbar v-model="snackbar.show" :color="snackbar.color" timeout="3000" data-test="snackbar">{{ snackbar.text }}</v-snackbar>
</template>
