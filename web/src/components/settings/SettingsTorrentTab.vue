<script setup lang="ts">
/**
 * BitTorrent, beside Usenet rather than under Media (RD-110-29). Above the settings, what the
 * engine's network layer is doing right now (RD-190-22).
 */
import type { Settings } from '@/api/types'
import SettingsTorrentCard from '@/components/SettingsTorrentCard.vue'
import SettingsServiceOffAlert from '@/components/settings/SettingsServiceOffAlert.vue'
import SettingsTorrentNetworkStatus from '@/components/settings/SettingsTorrentNetworkStatus.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'

const settings = defineModel<Settings>({ required: true })
</script>

<template>
  <SettingsPage section="torrent">
    <SettingsServiceOffAlert service="torrent" :enabled="settings.torrent_service_enabled" />
    <SettingsTorrentNetworkStatus />
    <SettingsTorrentCard v-model="settings" />
  </SettingsPage>
</template>
