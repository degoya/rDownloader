<script setup lang="ts">
/**
 * Says that a restored backup left the second factor behind (RD-1720-06): the password alone
 * signs in until a new one is set up. Closing it holds for this browser, until the service no
 * longer says so.
 */
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { useSetupStatusStore } from '@/stores/sharedResources'

const STORAGE_KEY = 'rdownloader.second-factor-notice-closed'

const { t } = useI18n()
const setup = useSetupStatusStore()
const closed = ref(remembered())
const shown = computed(() => setup.status?.second_factor_lost === true && !closed.value)

function remembered(): boolean {
  try {
    return localStorage.getItem(STORAGE_KEY) === 'true'
  } catch {
    return false
  }
}

function remember(value: boolean): void {
  closed.value = value
  try {
    if (value) localStorage.setItem(STORAGE_KEY, 'true')
    else localStorage.removeItem(STORAGE_KEY)
  } catch {
    // Without storage it comes back with the next visit.
  }
}

onMounted(async () => {
  if (!setup.status) await setup.fetchStatus()
  if (setup.status && !setup.status.second_factor_lost && closed.value) remember(false)
})
</script>

<template>
  <UAlert
    v-if="shown"
    class="shrink-0 rounded-none"
    color="warning"
    variant="subtle"
    icon="i-lucide-shield-alert"
    :title="t('auth.second_factor_lost.title')"
    :description="t('auth.second_factor_lost.text')"
    :actions="[{ label: t('auth.second_factor_lost.action'), to: '/settings/security?tab=signin', color: 'warning', variant: 'solid' }]"
    close
    data-testid="second-factor-notice"
    @update:open="remember(true)"
  />
</template>
