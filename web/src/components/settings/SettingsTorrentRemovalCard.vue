<script setup lang="ts">
/**
 * Whether Sonarr, Radarr and the like may remove a finished torrent they handed over, its files
 * with it (RD-1780-01). On by default; the card says what stays in every case.
 */
import { useI18n } from 'vue-i18n'

import type { Settings } from '@/api/types'
import SectionHeader from '@/components/SectionHeader.vue'

const settings = defineModel<Settings>({ required: true })
const { t } = useI18n()
</script>

<template>
  <UCard as="section" data-settings-anchor="clients.torrent_removal" :ui="{ body: 'space-y-4' }">
    <SectionHeader
      :eyebrow="t('settings.client_torrent_removal.eyebrow')"
      :title="t('settings.client_torrent_removal.title')"
      :description="t('settings.client_torrent_removal.description')"
      level="sub"
    />
    <UFormField :label="t('settings.client_torrent_removal.enabled.label')" :description="t('settings.client_torrent_removal.enabled.description')" orientation="horizontal" class="border-t border-muted pt-4">
      <USwitch v-model="settings.client_torrent_removal" data-testid="torrent-removal-switch" />
    </UFormField>
  </UCard>
</template>
