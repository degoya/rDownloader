<script setup lang="ts">
/**
 * The queue, its order (package by package, RD-1410-01) and its retries (RD-1120-21; their stages after the fast five, RD-1340-01): the NNTP limits went to *Usenet*, the speed and upload
 * limits to *Bandwidth*, the storage capacity to *Storage & rules*, the UI port and the admin
 * login to *Security*. Mirror detection went to the *LinkGrabber* page and the import history to
 * *System › Logs & retention* (RD-1120-23). The SHA-256 stays: the scheduler computes it for each
 * file as the transfer finishes, before a package reaches post-processing.
 */
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import type { Settings } from '@/api/types'
import NumberWithUnit from '@/components/NumberWithUnit.vue'
import SettingsAccountTrafficCard from '@/components/settings/SettingsAccountTrafficCard.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'
import { WHOLE } from '@/utils/numberInput'

const settings = defineModel<Settings>({ required: true })
const { t } = useI18n()

/** Package by package (RD-1410-01); the field is named by hand until the schema is regenerated. */
type QueueOrderSettings = Settings & { sequential_packages?: boolean }
const sequentialPackages = computed({
  get: () => (settings.value as QueueOrderSettings).sequential_packages ?? false,
  set: (on: boolean) => { (settings.value as QueueOrderSettings).sequential_packages = on }
})
</script>

<template>
  <SettingsPage section="general">
    <UCard as="section" :ui="{ body: 'grid gap-4' }">
      <UFormField data-settings-anchor="general.active_files" :label="t('settings.active_files.label')" :description="t('settings.active_files.description')">
        <UInputNumber v-model="settings.max_active_files" required :min="1" :max="32" :format-options="WHOLE" increment decrement class="mt-2 w-full" />
      </UFormField>
      <UFormField data-settings-anchor="general.sequential_packages" :label="t('settings.sequential_packages.label')" :description="t('settings.sequential_packages.description')" orientation="horizontal">
        <USwitch v-model="sequentialPackages" data-testid="sequential-packages-switch" />
      </UFormField>
      <UFormField :label="t('settings.chunks.label')" :description="t('settings.chunks.description')">
        <UInputNumber v-model="settings.max_chunks_per_file" required :min="1" :max="16" :format-options="WHOLE" increment decrement class="mt-2 w-full" />
      </UFormField>
      <UFormField data-settings-anchor="general.connections_per_host" :label="t('settings.connections_per_host.label')" :description="t('settings.connections_per_host.description')">
        <UInputNumber v-model="settings.max_connections_per_host" required :min="0" :max="32" :format-options="WHOLE" increment decrement class="mt-2 w-full" />
      </UFormField>
      <UFormField data-settings-anchor="general.replace_slow_connections" :label="t('settings.replace_slow_connections.label')" :description="t('settings.replace_slow_connections.description')" orientation="horizontal">
        <USwitch v-model="settings.replace_slow_connections" data-testid="replace-slow-connections-switch" />
      </UFormField>
      <UFormField data-settings-anchor="general.retries" :label="t('settings.retries.label')" :description="t('settings.retries.description')">
        <UInputNumber v-model="settings.max_retries" required :min="0" :max="100" :format-options="WHOLE" increment decrement class="mt-2 w-full" />
      </UFormField>
      <UFormField data-settings-anchor="general.retry_stages" :label="t('settings.retry_middle.label')" :description="t('settings.retry_middle.description')">
        <UInputNumber v-model="settings.retry_middle_attempts" required :min="0" :max="10" :format-options="WHOLE" increment decrement class="mt-2 w-full" data-testid="retry-middle-attempts" />
      </UFormField>
      <UFormField :label="t('settings.retry_long_wait.label')" :description="t('settings.retry_long_wait.description')">
        <NumberWithUnit v-model="settings.retry_long_wait_minutes" unit="min" required :min="1" :max="1440" :format-options="WHOLE" increment decrement class="mt-2 w-full" data-testid="retry-long-wait" />
      </UFormField>
      <USeparator />
      <div>
        <UFormField data-settings-anchor="general.auto_retry" :label="t('settings.auto_retry.label')" :description="t('settings.auto_retry.description')" orientation="horizontal">
          <USwitch v-model="settings.auto_retry_failed" data-testid="auto-retry-switch" />
        </UFormField>
        <div v-if="settings.auto_retry_failed" class="mt-4 grid gap-4" data-testid="auto-retry-options">
          <UFormField :label="t('settings.auto_retry.interval_label')" :description="t('settings.auto_retry.interval_description')">
            <NumberWithUnit v-model="settings.auto_retry_interval_hours" unit="h" required :min="1" :max="24" :format-options="WHOLE" increment decrement class="mt-2 w-full" data-testid="auto-retry-interval" />
          </UFormField>
          <UFormField :label="t('settings.auto_retry.rounds_label')" :description="t('settings.auto_retry.rounds_description')">
            <UInputNumber v-model="settings.auto_retry_max_rounds" required :min="0" :max="100" :format-options="WHOLE" increment decrement class="mt-2 w-full" data-testid="auto-retry-rounds" />
          </UFormField>
        </div>
      </div>
      <USeparator />
      <SettingsAccountTrafficCard v-model="settings" />
      <USeparator />
      <div>
        <UFormField data-settings-anchor="general.auto_remove" :label="t('settings.auto_remove.label')" :description="t('settings.auto_remove.description')" orientation="horizontal">
          <USwitch v-model="settings.auto_remove_finished" />
        </UFormField>
        <div v-if="settings.auto_remove_finished" class="mt-4 grid gap-4">
          <UFormField :label="t('settings.auto_remove.delay_label')" :description="t('settings.auto_remove.delay_description')">
            <NumberWithUnit v-model="settings.auto_remove_delay_hours" unit="h" required :min="1" :max="720" :format-options="WHOLE" class="mt-2 w-full" />
          </UFormField>
          <UFormField :label="t('settings.auto_remove.keep_failed_label')" :description="t('settings.auto_remove.keep_failed_description')" orientation="horizontal">
            <USwitch v-model="settings.auto_remove_keep_failed" />
          </UFormField>
        </div>
      </div>
      <USeparator />
      <UFormField data-settings-anchor="general.clear_failed_delete_files" :label="t('settings.clear_failed_delete_files.label')" :description="t('settings.clear_failed_delete_files.description')" orientation="horizontal">
        <USwitch v-model="settings.clear_failed_delete_files" data-testid="clear-failed-delete-files" />
      </UFormField>
      <USeparator />
      <UFormField data-settings-anchor="general.package_reset_delete_extracted" :label="t('settings.package_reset_delete_extracted.label')" :description="t('settings.package_reset_delete_extracted.description')" orientation="horizontal">
        <USwitch v-model="settings.package_reset_delete_extracted" data-testid="package-reset-delete-extracted" />
      </UFormField>
      <USeparator />
      <UFormField data-settings-anchor="general.sha256" :label="t('settings.sha256.label')" :description="t('settings.sha256.description')" orientation="horizontal">
        <USwitch v-model="settings.generate_sha256" />
      </UFormField>
    </UCard>
  </SettingsPage>
</template>
