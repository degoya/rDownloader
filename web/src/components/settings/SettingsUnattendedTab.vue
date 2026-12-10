<script setup lang="ts">
/**
 * Unattended operation: quiet hours, the completion action and the power context. The card is
 * the one that used to sit under Bandwidth (RD-110-29); it edits the settings document, so this
 * page shows the save bar.
 */
import type { Settings } from '@/api/types'
import SettingsPowerCard from '@/components/settings/SettingsPowerCard.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'

const settings = defineModel<Settings>({ required: true })
</script>

<template>
  <SettingsPage section="unattended">
    <SettingsPowerCard v-model="settings" />
  </SettingsPage>
</template>
