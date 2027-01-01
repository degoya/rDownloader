<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import type { QueueOverview } from '@/api/types'
import { formatBytes, formatBytesOf, formatDuration, formatPercent, toBytes } from '@/utils/format'

/**
 * The queue at a glance (owner's sketch, 2027-01-01): a card each for what waits, runs and is
 * done, counted in packages with their files below, and a wide one for the bytes that are to be
 * fetched. Paused packages and those that need a look have a card only while there are any; both
 * open the list on their files.
 */
const props = defineProps<{
  overview: QueueOverview
  /** Seconds until the queue is through, or `null` when no honest figure exists. */
  etaSeconds: number | null
}>()
const emit = defineEmits<{ show: [filter: 'paused' | 'failed'] }>()
const { t } = useI18n()

interface StateCard {
  key: string
  icon: string
  color: string
  label: string
  packages: number
  /** One line each. */
  files: string[]
  filter?: 'paused' | 'failed'
}

const files = (count: number): string[] => [t('downloads.summary.files', { count }, count)]

const cards = computed<StateCard[]>(() => {
  const { packages, files: counts } = props.overview
  const list: StateCard[] = [
    { key: 'queued', icon: 'i-lucide-clock', color: 'text-info', label: t('downloads.summary.queued'), packages: packages.queued, files: files(counts.queued) },
    { key: 'active', icon: 'i-lucide-download', color: 'text-primary', label: t('downloads.summary.active'), packages: packages.active, files: files(counts.active) },
    {
      key: 'completed',
      icon: 'i-lucide-circle-check',
      color: 'text-success',
      label: t('downloads.summary.completed'),
      // A torrent being seeded has everything it came for.
      packages: packages.completed + packages.seeding,
      files: [
        t('downloads.summary.files_completed', { count: counts.completed }, counts.completed),
        ...(counts.seeding ? [t('downloads.summary.files_seeding', { count: counts.seeding })] : [])
      ]
    }
  ]
  // The files decide whether a card is there: one failed file inside a running package is in no
  // package count of its own, and must not go unseen for it.
  if (counts.paused) {
    list.push({ key: 'paused', icon: 'i-lucide-circle-pause', color: 'text-toned', label: t('downloads.summary.paused'), packages: packages.paused, files: files(counts.paused), filter: 'paused' })
  }
  if (counts.blocked || counts.failed) {
    list.push({
      key: 'attention',
      icon: 'i-lucide-triangle-alert',
      color: 'text-warning',
      label: t('downloads.summary.attention'),
      packages: packages.blocked + packages.failed,
      files: [
        ...(counts.failed ? [t('downloads.summary.files_failed', { count: counts.failed }, counts.failed)] : []),
        ...(counts.blocked ? [t('downloads.summary.files_blocked', { count: counts.blocked }, counts.blocked)] : [])
      ],
      filter: 'failed'
    })
  }
  return list
})

const amount = computed(() => formatBytesOf(props.overview.committed_bytes, props.overview.total_bytes))
/** Whole percent, never rounded up to 100; `null` without a known total or with nothing to fetch. */
const percent = computed(() => {
  const total = toBytes(props.overview.total_bytes ?? '')
  const done = toBytes(props.overview.committed_bytes)
  return total && done !== null ? Number(done * 100n / total) : null
})
const left = computed(() => t('downloads.summary.left', { value: props.overview.remaining_bytes ? formatBytes(props.overview.remaining_bytes) : '—' }))
// A dash rather than a number: without a rate, or with a size still unknown, there is nothing to
// estimate from.
const eta = computed(() => {
  const time = formatDuration(props.etaSeconds)
  if (!time) return t('downloads.summary.eta_unknown')
  return (props.etaSeconds ?? 0) >= 3600 ? t('downloads.summary.eta_hours', { time }) : t('downloads.summary.eta_minutes', { time })
})
</script>

<template>
  <!-- Two cards side by side on a phone; in one row with the progress where all of them fit. -->
  <div class="flex flex-wrap gap-3" data-testid="queue-overview">
    <UCard
      v-for="card in cards"
      :key="card.key"
      variant="outline"
      class="relative min-w-0 shrink-0 grow basis-[calc(50%-0.375rem)] sm:basis-40"
      :class="{ 'hover:bg-elevated': card.filter }"
      :ui="{ body: 'p-4 sm:p-5' }"
      :data-card="card.key"
    >
      <p class="flex min-w-0 items-center gap-2 font-medium" :class="card.color">
        <UIcon :name="card.icon" class="size-5 shrink-0" />
        <!-- The button covers its card, so the whole card is the target. -->
        <UButton
          v-if="card.filter"
          color="neutral"
          variant="link"
          class="min-w-0 p-0 text-left text-base font-medium text-inherit after:absolute after:inset-0 hover:text-inherit"
          :aria-label="t('downloads.summary.show', { label: card.label })"
          @click="emit('show', card.filter)"
        >
          {{ card.label }}
        </UButton>
        <span v-else class="min-w-0">{{ card.label }}</span>
      </p>
      <p class="mt-3 flex flex-wrap items-baseline gap-x-2">
        <span class="numeric text-3xl font-semibold text-highlighted">{{ card.packages }}</span>
        <span class="text-sm text-muted">{{ t('downloads.summary.packages', card.packages) }}</span>
      </p>
      <p v-for="line in card.files" :key="line" class="mt-1 text-sm text-muted">{{ line }}</p>
    </UCard>

    <UCard variant="outline" class="min-w-0 shrink-0 grow-[3] basis-full lg:basis-96" :ui="{ body: 'p-4 sm:p-5' }" data-card="progress">
      <p class="font-medium text-highlighted">{{ t('downloads.summary.progress') }}</p>
      <div class="mt-3 flex items-baseline justify-between gap-3">
        <p class="min-w-0">
          <span class="numeric text-2xl font-semibold text-highlighted">{{ amount.done }}</span>
          <span class="numeric text-sm text-muted">{{ ' ' }}{{ t('downloads.summary.of_total', { total: amount.total }) }}</span>
        </p>
        <p class="numeric shrink-0 font-semibold text-primary">{{ percent === null ? '—' : formatPercent(percent) }}</p>
      </div>
      <UProgress
        :model-value="percent ?? 0"
        :get-value-label="() => t('downloads.summary.progress')"
        class="mt-2"
      />
      <div class="numeric mt-2 flex flex-wrap justify-between gap-x-3 text-sm text-muted">
        <span>{{ left }}</span>
        <span :title="t('downloads.summary.eta_hint')">{{ eta }}</span>
      </div>
    </UCard>
  </div>
</template>
