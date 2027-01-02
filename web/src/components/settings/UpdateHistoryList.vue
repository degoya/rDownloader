<script setup lang="ts">
import { useI18n } from 'vue-i18n'

import type { UpdateHistoryEntry } from '@/api/updates'
import { translateServerMessage } from '@/i18n/server'
import { formatMoment } from '@/utils/format'

/**
 * The updates so far (RD-1790-02), folded at the end of the update card: when, from which version to
 * which, how it ended and, for one that did not work, why. Versions and codes only; what a script
 * printed never reaches the interface.
 */
defineProps<{ entries: UpdateHistoryEntry[] }>()

const { t } = useI18n()

const COLOURS = { done: 'success', rolled_back: 'warning', failed: 'error', older_version: 'neutral' } as const

function reasonOf(entry: UpdateHistoryEntry): string | null {
  return entry.reason ? translateServerMessage({ code: entry.reason }) : null
}
</script>

<template>
  <UCollapsible data-testid="update-history">
    <template #default="{ open }">
      <UButton size="xs" color="neutral" variant="ghost" class="-ml-2" :icon="open ? 'i-lucide-chevron-down' : 'i-lucide-chevron-right'" :aria-expanded="open" :label="t('system.updates.history.title')" />
    </template>
    <template #content>
      <USeparator class="mb-2" />
      <p class="mb-2 text-xs leading-5 text-muted">{{ t('system.updates.history.description') }}</p>
      <ul class="grid gap-2">
        <li v-for="(entry, index) in entries" :key="`${entry.at}-${index}`" class="text-sm">
          <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
            <span class="text-muted">{{ formatMoment(entry.at) }}</span>
            <span class="text-highlighted">{{ t('system.updates.history.change', { from: entry.from_version, to: entry.to_version }) }}</span>
            <UBadge :color="COLOURS[entry.outcome]" variant="subtle" size="sm">{{ t(`system.updates.history.outcome.${entry.outcome}`) }}</UBadge>
          </div>
          <p v-if="reasonOf(entry)" class="text-xs leading-5 text-muted">{{ reasonOf(entry) }}</p>
        </li>
      </ul>
    </template>
  </UCollapsible>
</template>
