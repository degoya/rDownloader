<script setup lang="ts">
/**
 * Whether the service removes replaced plugin versions by itself (RD-1750-04). Saved on its own
 * like everything on this page, and never through a save bar: only this field is sent.
 */
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { responseError } from '@/api/client'
import { patchSettings } from '@/api/settingsDocument'
import { useSettingsStore } from '@/stores/settings'

const { t } = useI18n()
const store = useSettingsStore()
const saving = ref(false)
const error = ref<string | null>(null)
/** Null until the settings document was read: a switch that shows a guess would lie. */
const enabled = computed(() => store.settings === null
  ? null
  : store.settings.plugin_superseded_auto_remove !== false)

async function save(on: boolean): Promise<void> {
  saving.value = true
  error.value = null
  const answer = await patchSettings({ plugin_superseded_auto_remove: on })
  if (answer.data) store.settings = answer.data
  else error.value = responseError(answer)
  saving.value = false
}
</script>

<template>
  <div data-settings-anchor="plugins.auto_removal">
    <USwitch
      data-testid="plugin-auto-removal"
      :model-value="enabled === true"
      :disabled="saving || enabled === null"
      :label="t('plugins.installed.auto_removal.label')"
      :description="t('plugins.installed.auto_removal.description')"
      @update:model-value="save"
    />
    <UAlert v-if="error" class="mt-3" color="error" role="alert" :description="error" />
  </div>
</template>
