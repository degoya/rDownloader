<script setup lang="ts">
/**
 * Signing in switched off for this computer (RD-1120-21, from *General*), beside the password it
 * switches off; the page's warning about doing so behind a reverse proxy follows the same switch.
 */
import { watch } from 'vue'
import { useI18n } from 'vue-i18n'

import type { Settings } from '@/api/types'
import SectionHeader from '@/components/SectionHeader.vue'
import NewAccessConfirmation from '@/components/settings/NewAccessConfirmation.vue'
import { settingsPassword, signInStoredOff } from '@/composables/settingsPassword'

const settings = defineModel<Settings>({ required: true })
const { t } = useI18n()
watch(() => settings.value.admin_login_disabled, () => { settingsPassword.value = '' })
</script>

<template>
  <UCard as="section" :ui="{ body: 'grid gap-4' }">
    <SectionHeader :eyebrow="t('settings.admin_login.eyebrow')" :title="t('settings.admin_login.title')" />
    <UFormField data-settings-anchor="security.admin_login" :label="t('settings.admin_login.label')" orientation="horizontal">
      <template #description>
        {{ t('settings.admin_login.description') }}
        <span v-if="settings.admin_login_disabled" class="mt-1 block text-warning">{{ t('settings.admin_login.warning') }}</span>
      </template>
      <USwitch v-model="settings.admin_login_disabled" />
    </UFormField>
    <NewAccessConfirmation
      v-if="settings.admin_login_disabled && !signInStoredOff"
      v-model="settingsPassword"
      :hint="t('settings.admin_login.confirm_hint')"
      :hint-fresh="t('settings.admin_login.confirm_hint_fresh')"
    />
  </UCard>
</template>
