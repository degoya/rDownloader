<script setup lang="ts">
/**
 * Media, galleries and streams: the three external helpers, one tab each with its own service-off
 * notice (RD-1160-01). Torrents have their own page (RD-110-29).
 */
import type { Settings } from '@/api/types'
import SettingsGalleryCard from '@/components/SettingsGalleryCard.vue'
import SettingsMediaCard from '@/components/SettingsMediaCard.vue'
import SettingsStreamCard from '@/components/SettingsStreamCard.vue'
import SettingsServiceOffAlert from '@/components/settings/SettingsServiceOffAlert.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'

const settings = defineModel<Settings>({ required: true })
/** Owned by the settings view, which keeps it in the address (RD-180-15). */
const activeTab = defineModel<string>('subTab', { default: 'media' })
</script>

<template>
  <SettingsPage v-model:sub-tab="activeTab" section="media">
    <template #media>
      <div class="space-y-4">
        <SettingsServiceOffAlert service="media" :enabled="settings.media_service_enabled" />
        <SettingsMediaCard :model-value="settings" />
      </div>
    </template>
    <template #galleries>
      <div class="space-y-4">
        <SettingsServiceOffAlert service="gallery" :enabled="settings.gallery_service_enabled" />
        <SettingsGalleryCard :model-value="settings" />
      </div>
    </template>
    <template #streams>
      <div class="space-y-4">
        <SettingsServiceOffAlert service="recording" :enabled="settings.recording_service_enabled" />
        <SettingsStreamCard :model-value="settings" />
      </div>
    </template>
  </SettingsPage>
</template>
