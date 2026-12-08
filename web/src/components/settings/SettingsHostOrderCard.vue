<script setup lang="ts">
/**
 * *Order per hoster* (RD-1540-03): for a hoster several multihosters cover, which account its
 * links are offered to first. Each row is a hoster and its accounts in order, moved with *up*
 * and *down* like the accounts list; an account the row leaves out follows in the list's order.
 * A hoster is offered only while at least two active accounts cover it. Each change is saved at
 * once, as `multihoster_host_order` of the settings document.
 */
import { computed, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'

import { api, responseError } from '@/api/client'
import { patchSettings } from '@/api/settingsDocument'
import SectionHeader from '@/components/SectionHeader.vue'
import { useAccounts } from '@/stores/accounts'
import { useSettingsStore } from '@/stores/settings'
import { coveringAccounts, hostKey, moved, offeredHosters, rowAccounts } from '@/utils/hostOrder'

type HostOrder = Record<string, string[]>

const { t } = useI18n()
const { accounts, fetchAccounts } = useAccounts()
const settingsStore = useSettingsStore()
const order = ref<HostOrder>({})
const catalogues = ref<Record<string, string[]>>({})
const choice = ref<string | undefined>(undefined)
const saving = ref(false)
const error = ref<string | null>(null)

const rows = computed(() => Object.keys(order.value).sort().map((host) => {
  const covering = coveringAccounts(accounts.value, catalogues.value, host)
  return { host, accounts: rowAccounts(order.value[host] ?? [], covering) }
}))
const offered = computed(() => offeredHosters(accounts.value, catalogues.value, Object.keys(order.value)))
const offeredItems = computed(() => offered.value.map(host => ({ value: host, label: host })))

/** The catalogue of every active account, so the rows and the choice know who covers what. */
async function loadCatalogues(): Promise<void> {
  const entries = await Promise.all(accounts.value.filter(account => account.enabled).map(async (account) => {
    const response = await api.GET('/api/v1/accounts/{id}/hosters', { params: { path: { id: account.id } } })
    return [account.id, response.data?.hosters ?? []] as const
  }))
  catalogues.value = Object.fromEntries(entries)
}

async function save(next: HostOrder): Promise<void> {
  saving.value = true
  error.value = null
  const answer = await patchSettings({ multihoster_host_order: next })
  saving.value = false
  if (!answer.data) {
    error.value = responseError(answer)
    return
  }
  order.value = { ...answer.data.multihoster_host_order }
}

function addRow(): void {
  const host = choice.value
  if (!host) return
  choice.value = undefined
  const covering = coveringAccounts(accounts.value, catalogues.value, host)
  void save({ ...order.value, [hostKey(host)]: covering.map(account => account.id) })
}

function removeRow(host: string): void {
  const next = { ...order.value }
  delete next[host]
  void save(next)
}

function moveAccount(host: string, index: number, step: -1 | 1): void {
  const ids = rows.value.find(row => row.host === host)?.accounts.map(account => account.id) ?? []
  void save({ ...order.value, [host]: moved(ids, index, step) })
}

onMounted(async () => {
  await Promise.all([fetchAccounts(), settingsStore.fetchSettings()])
  order.value = { ...settingsStore.settings?.multihoster_host_order }
})
// The accounts arrive and change on their own (`account.changed`); the catalogues follow them.
watch(() => accounts.value.map(account => `${account.id}:${account.enabled}`).join(','), () => {
  void loadCatalogues()
}, { immediate: true })
</script>

<template>
  <UCard as="section" data-settings-anchor="accounts.host_order" data-testid="host-order-card">
    <SectionHeader :eyebrow="t('network.account.eyebrow')" :title="t('settings.host_order.title')" :description="t('settings.host_order.description')" />
    <UAlert v-if="error" class="mt-4" color="error" role="alert" :description="error" />
    <UEmpty v-if="!rows.length" class="mt-4" :description="t('settings.host_order.empty')" data-testid="host-order-empty" />
    <div v-else class="mt-4 grid gap-3">
      <div v-for="row in rows" :key="row.host" class="rounded-md border border-default p-3" :data-testid="`host-order-row-${row.host}`">
        <div class="flex items-center justify-between gap-2">
          <p class="truncate font-mono text-sm text-highlighted">{{ row.host }}</p>
          <UButton size="xs" color="error" variant="ghost" icon="i-lucide-trash-2" :aria-label="t('settings.host_order.remove', { host: row.host })" :title="t('settings.host_order.remove', { host: row.host })" :disabled="saving" @click="removeRow(row.host)" />
        </div>
        <ol class="mt-2 grid gap-1">
          <li v-for="(account, index) in row.accounts" :key="account.id" class="flex items-center gap-2">
            <span class="w-5 text-right text-xs text-muted">{{ index + 1 }}.</span>
            <span class="min-w-0 flex-1 truncate text-sm">{{ account.label }} <span class="font-mono text-2xs text-muted">{{ account.provider }}</span></span>
            <UButton size="xs" color="neutral" variant="ghost" icon="i-lucide-arrow-up" :aria-label="t('network.account.move_up')" :title="t('network.account.move_up')" :disabled="index === 0 || saving" @click="moveAccount(row.host, index, -1)" />
            <UButton size="xs" color="neutral" variant="ghost" icon="i-lucide-arrow-down" :aria-label="t('network.account.move_down')" :title="t('network.account.move_down')" :disabled="index === row.accounts.length - 1 || saving" @click="moveAccount(row.host, index, 1)" />
          </li>
        </ol>
      </div>
    </div>
    <div class="mt-4 flex flex-wrap items-center gap-2">
      <USelect v-model="choice" :items="offeredItems" value-key="value" class="w-64 max-w-full" :placeholder="t('settings.host_order.choose')" :aria-label="t('settings.host_order.choose')" :disabled="!offeredItems.length" data-testid="host-order-choice" />
      <UButton color="primary" variant="soft" icon="i-lucide-plus" :label="t('settings.host_order.add')" :disabled="!choice || saving" data-testid="host-order-add" @click="addRow" />
    </div>
  </UCard>
</template>
