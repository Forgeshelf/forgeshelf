<script setup lang="ts">
import type { ForgeInfo, Shelf, ShelfChannel, ShelfInput, SigningKey, Source } from '@forgeshelf/client';
import { onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

import ConfirmDialog from '@/components/ConfirmDialog.vue';
import HintText from '@/components/HintText.vue';
import ShelfDialog from '@/components/ShelfDialog.vue';
import ShelfEnvironments from '@/components/ShelfEnvironments.vue';
import { client } from '@/services/client';
import { copyText } from '@/services/clipboard';
import { errorMessage } from '@/services/errors';
import { alpineKeyName, FORMAT_COLORS, SHELF_PACKAGE_FORMAT } from '@/services/formats';
import { forgeIcon, relativeTime } from '@/services/format';
import { fdroidAddUrl, fdroidRepoUrl, qrSvg } from '@/services/fdroid';
import {
  alpineSnippet,
  appimageSnippet,
  aptSnippet,
  archSnippet,
  type Channel,
  rpmSnippet,
  TOKEN_PLACEHOLDER,
} from '@/services/snippets';
import { useAuth } from '@/store';

const { t, locale } = useI18n();

const shelves = ref<Shelf[]>([]);
const sources = ref<Source[]>([]);
const forges = ref<ForgeInfo[]>([]);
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
  apt: { title: 'APT', icon: 'mdi-debian', color: FORMAT_COLORS[SHELF_PACKAGE_FORMAT.apt], ext: '.deb' },
  rpm: { title: 'RPM', icon: 'mdi-fedora', color: FORMAT_COLORS[SHELF_PACKAGE_FORMAT.rpm], ext: '.rpm' },
  fdroid: { title: 'F-Droid', icon: 'mdi-android', color: FORMAT_COLORS[SHELF_PACKAGE_FORMAT.fdroid], ext: '.apk' },
  alpine: { title: 'Alpine', icon: 'mdi-image-filter-hdr', color: FORMAT_COLORS[SHELF_PACKAGE_FORMAT.alpine], ext: '.apk' },
  arch: { title: 'Arch', icon: 'mdi-arch', color: FORMAT_COLORS[SHELF_PACKAGE_FORMAT.arch], ext: '.pkg.tar.zst' },
  appimage: {
    title: 'AppImage',
    icon: 'mdi-application-outline',
    color: FORMAT_COLORS[SHELF_PACKAGE_FORMAT.appimage],
    ext: '.AppImage',
  },
};

const keyError = ref<string | null>(null);

/** Shelves and signing key load independently: one failing does not hide
 *  the other. */
async function load() {
  loading.value = true;
  loadError.value = null;
  keyError.value = null;
  const [list, key] = await Promise.allSettled([client.listShelves(), client.getSigningKey()]);
  if (list.status === 'fulfilled') shelves.value = list.value;
  else loadError.value = errorMessage(list.reason, t);
  if (key.status === 'fulfilled') signingKey.value = key.value;
  else keyError.value = errorMessage(key.reason, t);
  // For the sources' icons; GitHub's without them.
  client.listForges().then(
    (f) => (forges.value = f),
    () => undefined
  );
  // For the repository dialog; the page works without them.
  client.listSources().then(
    (s) => (sources.value = s),
    () => undefined
  );
  loading.value = false;
}

/** Where clients reach the server: the API's origin when it is elsewhere
 *  (`VITE_API_BASE_URL`), this page's otherwise. */
const apiOrigin = (import.meta.env.VITE_API_BASE_URL || window.location.origin).replace(/\/$/, '');
onMounted(load);

/** `ABCD EF01 …`, as gpg prints it. */
function groupFingerprint(fingerprint: string): string {
  return fingerprint.replace(/(.{4})/g, '$1 ').trim();
}

async function copy(text: string) {
  snackbar.value = (await copyText(text))
    ? { show: true, text: t('repositories.copied'), color: 'success' }
    : { show: true, text: t('common.copyFailed'), color: 'warning' };
}

/** Where clients point: the shelf root for APT (the channel is the suite),
 * the channel directory for RPM. */
function repositoryUrl(shelf: Shelf, channel: 'stable' | 'prerelease'): string {
  if (shelf.format === 'fdroid') return fdroidRepoUrl(apiOrigin, shelf.slug, channel);
  const root = shelf.slug === 'default' ? `/${shelf.format}` : `/s/${shelf.slug}/${shelf.format}`;
  return `${apiOrigin}${root}${['rpm', 'alpine', 'arch', 'appimage'].includes(shelf.format) ? `/${channel}` : ''}`;
}

function shelfRoot(shelf: Shelf): string {
  return `${apiOrigin}${shelf.slug === 'default' ? `/${shelf.format}` : `/s/${shelf.slug}/${shelf.format}`}`;
}

/** Per shelf: channel and access chosen for its snippet. A private shelf
 *  needs a token. */
const install = ref<Record<string, { channel: Channel; withToken: boolean }>>({});
watch(shelves, (list) => {
  for (const shelf of list) {
    const choice = (install.value[shelf.id] ??= { channel: 'stable', withToken: false });
    // Switching to private makes the token necessary.
    if (shelf.visibility === 'private') choice.withToken = true;
  }
});
function installOf(shelf: Shelf) {
  return install.value[shelf.id] ?? { channel: 'stable', withToken: shelf.visibility === 'private' };
}

function snippet(shelf: Shelf): string {
  const choice = installOf(shelf);
  const target = {
    root: shelfRoot(shelf),
    channel: choice.channel,
    name: shelf.slug === 'default' ? 'forgeshelf' : `forgeshelf-${shelf.slug}`,
    token: choice.withToken ? TOKEN_PLACEHOLDER : null,
  };
  if (shelf.format === 'fdroid') {
    const fingerprint = shelf.ownKey?.fingerprint ?? signingKey.value?.fdroid.fingerprint ?? '';
    return fdroidAddUrl(repositoryUrl(shelf, choice.channel), fingerprint, target.token);
  }
  if (shelf.format === 'alpine') {
    const fingerprint = shelf.ownKey?.fingerprint ?? signingKey.value?.fdroid.fingerprint ?? '';
    return alpineSnippet(target, alpineKeyName(fingerprint));
  }
  if (shelf.format === 'appimage') return appimageSnippet(target);
  if (shelf.format === 'arch') {
    return archSnippet(target, shelf.ownKey?.fingerprint ?? signingKey.value?.fingerprint ?? '');
  }
  return shelf.format === 'apt' ? aptSnippet(target) : rpmSnippet(target);
}

/** `shelf-apt` for a default shelf, `shelf-apt-team` for the others. */
function shelfTest(shelf: Shelf): string {
  return shelf.slug === 'default' ? `shelf-${shelf.format}` : `shelf-${shelf.format}-${shelf.slug}`;
}

const shelfDialog = ref(false);
const editingShelf = ref<Shelf | null>(null);
const shelfError = ref<string | null>(null);
const savingShelf = ref(false);

function openShelf(shelf: Shelf | null) {
  editingShelf.value = shelf;
  shelfError.value = null;
  shelfDialog.value = true;
}

async function saveShelf(input: ShelfInput) {
  savingShelf.value = true;
  shelfError.value = null;
  try {
    const saved = editingShelf.value
      ? await client.updateShelf(editingShelf.value.id, input)
      : await client.createShelf(input);
    shelfDialog.value = false;
    snackbar.value = { show: true, text: t('shelves.saved', { name: saved.name }), color: 'success' };
    await load();
  } catch (e) {
    shelfError.value = errorMessage(e, t);
  } finally {
    savingShelf.value = false;
  }
}

const toDeleteShelf = ref<Shelf | null>(null);
const deleteShelfOpen = ref(false);
const deletingShelf = ref(false);

async function deleteShelf() {
  if (!toDeleteShelf.value) return;
  deletingShelf.value = true;
  try {
    await client.deleteShelf(toDeleteShelf.value.id);
    deleteShelfOpen.value = false;
    await load();
  } catch (e) {
    snackbar.value = { show: true, text: errorMessage(e, t), color: 'error' };
  } finally {
    deletingShelf.value = false;
  }
}

const keyShelf = ref<Shelf | null>(null);
const keyConfirmOpen = ref(false);
const switchingKey = ref(false);

async function toggleKey() {
  const shelf = keyShelf.value;
  if (!shelf) return;
  switchingKey.value = true;
  try {
    const updated = shelf.ownKey ? await client.deleteShelfKey(shelf.id) : await client.createShelfKey(shelf.id);
    shelves.value = shelves.value.map((s) => (s.id === updated.id ? updated : s));
    keyConfirmOpen.value = false;
    snackbar.value = {
      show: true,
      text: updated.ownKey ? t('shelves.ownKeySet', { name: updated.name }) : t('shelves.instanceKeySet', { name: updated.name }),
      color: 'success',
    };
  } catch (e) {
    snackbar.value = { show: true, text: errorMessage(e, t), color: 'error' };
  } finally {
    switchingKey.value = false;
  }
}

function channelLabel(channel: ShelfChannel): string {
  return t('repositories.packages', channel.packages);
}
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mb-2">
    <h1 class="text-h4">{{ t('repositories.title') }}</h1>
    <v-spacer />
    <v-btn v-if="auth.canAdminInstance" color="accent" prepend-icon="mdi-plus" data-test="create-shelf" @click="openShelf(null)">
      {{ t('shelves.create') }}
    </v-btn>
  </div>
  <p class="text-medium-emphasis mb-6">{{ t('repositories.intro') }}</p>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4" data-test="load-error">{{ loadError }}</v-alert>
  <v-progress-linear v-if="loading" indeterminate color="accent" class="mb-4" />

  <v-row v-if="!loading && !loadError">
    <!-- One repository per row: addresses and channels need the width. -->
    <v-col v-for="shelf in shelves.filter((x) => !x.sourceId)" :key="shelf.id" cols="12">
      <v-card variant="outlined" height="100%" :data-test="shelfTest(shelf)">
        <v-card-item>
          <template #prepend>
            <v-avatar :color="FORMATS[shelf.format].color" variant="tonal" rounded="lg">
              <v-icon :icon="FORMATS[shelf.format].icon" />
            </v-avatar>
          </template>
          <v-card-title>
            {{ FORMATS[shelf.format].title }}<template v-if="shelf.slug !== 'default'"> · {{ shelf.name }}</template>
          </v-card-title>
          <v-card-subtitle>
            <template v-if="shelf.slug === 'default'">{{ shelf.name }}</template>
            <code v-else>/s/{{ shelf.slug }}/{{ shelf.format }}</code>
            · {{ FORMATS[shelf.format].ext }}
            · {{ shelf.autoInclude ? t('shelves.everySource') : t('shelves.chosenSources', shelf.sources.length) }}
          </v-card-subtitle>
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
            <div class="text-overline">{{ t('repositories.channels') }}</div>
            <v-table density="compact" class="mb-3" data-test="channels">
              <tbody>
                <tr v-for="name in ['stable', 'prerelease'] as const" :key="name">
                  <td>
                    <div>{{ t(`repositories.channel.${name}`) }}</div>
                    <div class="d-flex align-center">
                      <code class="text-caption text-no-wrap" :data-test="`url-${name}`">{{ repositoryUrl(shelf, name) }}</code>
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
                    <HintText
                      v-if="shelf.channels[name].published"
                      :text="t('repositories.published', { when: relativeTime(shelf.channels[name].published!.publishedAt, locale) })"
                      :hint="new Date(shelf.channels[name].published!.publishedAt).toLocaleString(locale)"
                    />
                    <span v-else>{{ t('repositories.notPublished') }}</span>
                  </td>
                  <td class="text-end">
                    <v-tooltip v-if="shelf.channels[name].pending" :text="t('repositories.pendingHint')" location="top">
                      <template #activator="{ props: tip }">
                        <v-chip v-bind="tip" size="x-small" variant="tonal" prepend-icon="mdi-timer-sand" tabindex="0">
                          {{ t('repositories.pending', { n: shelf.channels[name].pending }) }}
                        </v-chip>
                      </template>
                    </v-tooltip>
                    <v-tooltip v-if="shelf.channels[name].invalid" :text="t('repositories.invalidHint')" location="top">
                      <template #activator="{ props: tip }">
                        <v-chip v-bind="tip" size="x-small" variant="tonal" color="error" class="ms-1" tabindex="0">
                          {{ t('repositories.invalid', shelf.channels[name].invalid) }}
                        </v-chip>
                      </template>
                    </v-tooltip>
                  </td>
                </tr>
              </tbody>
            </v-table>

            <v-expansion-panels variant="accordion" class="mb-3">
              <v-expansion-panel :data-test="`install-${shelf.format}`">
                <v-expansion-panel-title>
                  <v-icon icon="mdi-console" size="small" class="me-2" />
                  {{ t('repositories.install.title') }}
                </v-expansion-panel-title>
                <v-expansion-panel-text>
                  <div class="d-flex flex-wrap ga-4 mb-2">
                    <v-btn-toggle
                      v-model="installOf(shelf).channel"
                      mandatory
                      density="compact"
                      variant="outlined"
                      divided
                      :aria-label="t('repositories.channels')"
                    >
                      <v-btn value="stable" data-test="install-stable">{{ t('repositories.channel.stable') }}</v-btn>
                      <v-btn value="prerelease" data-test="install-prerelease">{{ t('repositories.channel.prerelease') }}</v-btn>
                    </v-btn-toggle>
                    <v-btn-toggle
                      v-model="installOf(shelf).withToken"
                      mandatory
                      density="compact"
                      variant="outlined"
                      divided
                      :aria-label="t('repositories.install.access')"
                    >
                      <v-btn :value="false" :disabled="shelf.visibility === 'private'" data-test="install-anonymous">
                        {{ t('repositories.install.anonymous') }}
                      </v-btn>
                      <v-btn :value="true" data-test="install-token">{{ t('repositories.install.withToken') }}</v-btn>
                    </v-btn-toggle>
                  </div>
                  <p v-if="installOf(shelf).withToken" class="text-body-2 text-medium-emphasis mb-2">
                    {{ t('repositories.install.tokenHint', { placeholder: TOKEN_PLACEHOLDER }) }}
                    <router-link v-if="auth.canMaintainInstance" :to="{ name: 'tokens' }">{{ t('repositories.install.createToken') }}</router-link>
                  </p>
                  <div v-if="shelf.format === 'fdroid'" class="d-flex flex-wrap ga-4 align-start" data-test="fdroid-install">
                    <div class="flex-grow-1" style="min-width: 0">
                      <p class="text-body-2 mb-2">{{ t('repositories.install.fdroidHint') }}</p>
                      <div class="snippet-wrapper">
                        <pre class="snippet text-body-2 pa-3 rounded" data-test="snippet-fdroid">{{ snippet(shelf) }}</pre>
                        <v-btn
                          class="snippet-copy"
                          icon="mdi-content-copy"
                          size="small"
                          variant="text"
                          :aria-label="t('repositories.copyUrl')"
                          data-test="copy-snippet-fdroid"
                          @click="copy(snippet(shelf))"
                        />
                      </div>
                      <p v-if="installOf(shelf).withToken" class="text-caption text-medium-emphasis mt-2">
                        {{ t('repositories.install.fdroidTokenHint') }}
                      </p>
                    </div>
                    <!-- A QR code is only useful without a secret to fill in. -->
                    <div
                      v-if="!installOf(shelf).withToken"
                      class="qr rounded"
                      role="img"
                      :aria-label="t('repositories.install.qr')"
                      data-test="fdroid-qr"
                      v-html="qrSvg(snippet(shelf))"
                    />
                  </div>
                  <div v-else class="snippet-wrapper">
                    <pre class="snippet text-body-2 pa-3 rounded" :data-test="`snippet-${shelf.format}`">{{ snippet(shelf) }}</pre>
                    <v-btn
                      class="snippet-copy"
                      icon="mdi-content-copy"
                      size="small"
                      variant="text"
                      :aria-label="t('repositories.install.copy')"
                      :data-test="`copy-snippet-${shelf.format}`"
                      @click="copy(snippet(shelf))"
                    />
                  </div>
                </v-expansion-panel-text>
              </v-expansion-panel>
            </v-expansion-panels>

          <div class="text-overline">{{ t('repositories.sources') }}</div>
          <div v-if="shelf.sources.length" class="d-flex flex-wrap ga-1" data-test="shelf-sources">
            <v-chip
              v-for="s in shelf.sources"
              :key="s.id"
              size="small"
              variant="outlined"
              :to="{ name: 'source', params: { id: s.id } }"
              :class="{ 'text-disabled': !s.enabled }"
              :prepend-icon="forgeIcon(forges.find((f) => f.id === s.forgeId)?.kind)"
            >
              {{ s.owner }}/{{ s.repo }}
              <span v-if="!s.enabled" class="ms-1">({{ t('repositories.sourceDisabled') }})</span>
            </v-chip>
          </div>
          <div v-else class="text-body-2 text-medium-emphasis" data-test="no-sources">
            {{ t('repositories.noSources', { ext: FORMATS[shelf.format].ext }) }}
            <router-link :to="{ name: 'sources' }">{{ t('repositories.addSource') }}</router-link>
          </div>
          <div v-if="shelf.ownKey" class="text-caption mt-3" data-test="own-key">
            <v-icon icon="mdi-key-variant" size="x-small" class="me-1" />
            {{ t('shelves.ownKey', { algorithm: shelf.ownKey.algorithm }) }}
            <code>{{ groupFingerprint(shelf.ownKey.fingerprint.toUpperCase()) }}</code>
          </div>
          <ShelfEnvironments
            :shelf="shelf"
            :root="shelfRoot(shelf)"
            :can-admin="auth.canAdminShelf(shelf.id)"
            @notify="(text, color) => (snackbar = { show: true, text, color })"
          />
        </v-card-text>
        <v-card-actions v-if="auth.canAdminShelf(shelf.id)">
          <v-btn
            variant="text"
            size="small"
            :prepend-icon="shelf.visibility === 'public' ? 'mdi-lock' : 'mdi-earth'"
            data-test="toggle-visibility"
            @click="askToggle(shelf)"
          >
            {{ t(shelf.visibility === 'public' ? 'repositories.makePrivate' : 'repositories.makePublic') }}
          </v-btn>
          <v-btn variant="text" size="small" prepend-icon="mdi-pencil" data-test="edit-shelf" @click="openShelf(shelf)">
            {{ t('shelves.editShort') }}
          </v-btn>
          <v-btn
            variant="text"
            size="small"
            prepend-icon="mdi-key-variant"
            data-test="toggle-key"
            @click="(keyShelf = shelf), (keyConfirmOpen = true)"
          >
            {{ shelf.ownKey ? t('shelves.useInstanceKey') : t('shelves.useOwnKey') }}
          </v-btn>
          <v-spacer />
          <v-btn
            v-if="auth.canAdminInstance && shelf.slug !== 'default'"
            variant="text"
            size="small"
            color="error"
            prepend-icon="mdi-delete"
            data-test="delete-shelf"
            @click="(toDeleteShelf = shelf), (deleteShelfOpen = true)"
          >
            {{ t('common.delete') }}
          </v-btn>
        </v-card-actions>
      </v-card>
    </v-col>

    <v-col v-if="shelves.some((x) => x.sourceId)" cols="12">
      <v-alert type="info" variant="tonal" density="compact" data-test="source-shelves">
        {{ t('shelves.perSource', shelves.filter((x) => x.sourceId).length) }}
      </v-alert>
    </v-col>
    <v-col v-if="keyError" cols="12">
      <v-alert type="warning" variant="tonal" data-test="key-error">{{ t('repositories.keyUnavailable', { error: keyError }) }}</v-alert>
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
            <v-btn variant="tonal" prepend-icon="mdi-download" :href="`${apiOrigin}/apt/public.key`" download="forgeshelf.asc">
              {{ t('repositories.downloadKey') }}
            </v-btn>
          </div>
          <v-divider class="my-4" />
          <div class="text-subtitle-2">{{ t('repositories.fdroidKey') }}</div>
          <p class="text-body-2 text-medium-emphasis mb-2">{{ t('repositories.fdroidKeyHint') }}</p>
          <div class="d-flex align-center flex-wrap ga-2">
            <code class="text-body-2 text-break" data-test="fdroid-fingerprint">{{ groupFingerprint(signingKey.fdroid.fingerprint.toUpperCase()) }}</code>
            <v-btn
              icon="mdi-content-copy"
              size="small"
              variant="text"
              :aria-label="t('repositories.copyFingerprint')"
              @click="copy(signingKey.fdroid.fingerprint)"
            />
          </div>
        </v-card-text>
      </v-card>
    </v-col>
  </v-row>

  <ConfirmDialog
    v-if="confirmOpen"
    v-model="confirmOpen"
    :title="t(toToggle?.visibility === 'public' ? 'repositories.makePrivate' : 'repositories.makePublic')"
    :message="t(toToggle?.visibility === 'public' ? 'repositories.privateWarning' : 'repositories.publicWarning')"
    :confirm-label="t('repositories.confirmVisibility')"
    :loading="toggling"
    @confirm="toggleVisibility"
  />

  <ShelfDialog
    v-model="shelfDialog"
    :shelf="editingShelf"
    :sources="sources"
    :error="shelfError"
    :saving="savingShelf"
    @submit="saveShelf"
  />
  <ConfirmDialog
    v-if="deleteShelfOpen"
    v-model="deleteShelfOpen"
    :title="t('shelves.deleteTitle')"
    :message="t('shelves.deleteMessage', { name: toDeleteShelf?.name ?? '' })"
    :confirm-label="t('common.delete')"
    :loading="deletingShelf"
    @confirm="deleteShelf"
  />

  <ConfirmDialog
    v-if="keyConfirmOpen"
    v-model="keyConfirmOpen"
    :title="keyShelf?.ownKey ? t('shelves.useInstanceKey') : t('shelves.useOwnKey')"
    :message="t('shelves.keyWarning', { name: keyShelf?.name ?? '' })"
    :confirm-label="t('repositories.confirmVisibility')"
    :loading="switchingKey"
    @confirm="toggleKey"
  />

  <v-snackbar v-model="snackbar.show" :color="snackbar.color" timeout="3000" data-test="snackbar">{{ snackbar.text }}</v-snackbar>
</template>

<style scoped>
.snippet-wrapper {
  position: relative;
}
.snippet {
  background: rgba(var(--v-theme-on-surface), 0.06);
  overflow-x: auto;
  white-space: pre;
  /* Room for the copy button. */
  padding-inline-end: 3rem !important;
}
.qr {
  width: 10rem;
  flex-shrink: 0;
  /* The code stays dark on light, as scanners expect. */
  background: #fff;
}
.qr :deep(svg) {
  display: block;
  width: 100%;
  height: auto;
}
.snippet-copy {
  position: absolute;
  top: 0.25rem;
  inset-inline-end: 0.25rem;
}
</style>
