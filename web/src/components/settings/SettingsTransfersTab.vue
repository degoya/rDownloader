<script setup lang="ts">
/**
 * FTP, SFTP, WebDAV & S3: the remote credentials card that used to sit under Network (RD-110-29)
 * on *FTP, SFTP & WebDAV*, and the object storage profiles (RD-150-04), which save themselves,
 * on *S3* (RD-1160-01). The logins and host keys save themselves; the limits at the credentials
 * card's foot are settings-document fields, so that tab shows the save bar.
 */
import type { Settings } from '@/api/types'
import SettingsObjectStorageCard from '@/components/settings/SettingsObjectStorageCard.vue'
import SettingsRemoteCredentialsCard from '@/components/settings/SettingsRemoteCredentialsCard.vue'
import SettingsServiceOffAlert from '@/components/settings/SettingsServiceOffAlert.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'

const settings = defineModel<Settings>({ required: true })
/** Owned by the settings view, which keeps it in the address (RD-180-15). */
const activeTab = defineModel<string>('subTab', { default: 'remote' })
</script>

<template>
  <SettingsPage v-model:sub-tab="activeTab" section="transfers">
    <template #remote>
      <div class="space-y-6">
        <SettingsServiceOffAlert service="remote" :enabled="settings.remote_service_enabled" />
        <SettingsRemoteCredentialsCard :settings="settings" />
      </div>
    </template>
    <template #s3>
      <SettingsObjectStorageCard />
    </template>
  </SettingsPage>
</template>
