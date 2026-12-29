<script setup lang="ts">
/**
 * How fast each hoster delivered over the page's range, and what may hold a slow one back
 * (RD-1750-02). The service decides the verdict and sends a code; this card only words it, and
 * words it as the guess it is.
 */
import { computed } from 'vue'
import type { TableColumn } from '@nuxt/ui'
import { useI18n } from 'vue-i18n'

import type { HosterSpeed, HosterSpeedEntry } from '@/api/hosterSpeed'
import SectionHeader from '@/components/SectionHeader.vue'
import { useAccountProviders } from '@/composables/useAccountProviders'
import { formatBytes, formatRate } from '@/utils/format'

defineProps<{ speed: HosterSpeed }>()

const { t } = useI18n()
const { providerName } = useAccountProviders()

const FIGURE_CELL = { th: 'text-right', td: 'numeric whitespace-nowrap text-right' }
const columns = computed<TableColumn<HosterSpeedEntry>[]>(() => [
  { id: 'hoster', header: t('stats.hosters.hoster') },
  { id: 'average', header: t('stats.hosters.average'), meta: { class: FIGURE_CELL } },
  { id: 'peak', header: t('stats.hosters.peak'), meta: { class: FIGURE_CELL } },
  { id: 'bytes', header: t('stats.hosters.bytes'), meta: { class: FIGURE_CELL } },
  { id: 'verdict', header: t('stats.hosters.verdict') }
])
</script>

<template>
  <UCard as="section" data-stats="hosters">
    <SectionHeader :eyebrow="t('stats.eyebrow')" :title="t('stats.hosters.title')" :description="t('stats.hosters.description')" />
    <p class="mt-3 text-sm text-toned" data-testid="hoster-speed-overall">
      {{ t('stats.hosters.overall', { average: formatRate(speed.overall.average_bytes_per_second), peak: formatRate(speed.overall.peak_bytes_per_second) }) }}
    </p>
    <UTable
      class="mt-3"
      :data="speed.hosters"
      :columns="columns"
      :ui="{ th: 'px-0 py-2 pr-3 text-xs font-medium text-muted last:pr-0', td: 'px-0 py-2 pr-3 align-top text-sm last:pr-0' }"
    >
      <template #hoster-cell="{ row }">
        <span class="text-highlighted">{{ row.original.hoster ?? t('stats.hosters.other') }}</span>
        <span v-if="row.original.via" class="block text-xs text-muted">{{ t('stats.hosters.via', { service: providerName(row.original.via) }) }}</span>
      </template>
      <template #average-cell="{ row }">{{ formatRate(row.original.average_bytes_per_second) }}</template>
      <template #peak-cell="{ row }">{{ formatRate(row.original.peak_bytes_per_second) }}</template>
      <template #bytes-cell="{ row }">{{ formatBytes(String(row.original.bytes)) }}</template>
      <template #verdict-cell="{ row }">
        <span class="block min-w-48 whitespace-normal">{{ t(`stats.hosters.verdicts.${row.original.verdict}`) }}</span>
      </template>
    </UTable>
  </UCard>
</template>
