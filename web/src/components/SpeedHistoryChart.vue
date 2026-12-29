<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import { formatRate } from '@/utils/format'
import { averageTransferRate, HISTORY_WINDOW_MS, type TransferRateHistoryPoint } from '@/utils/transferRates'

const { t } = useI18n()

const props = defineProps<{
  currentRate: number
  points: TransferRateHistoryPoint[]
  compact?: boolean
}>()

const WIDTH = 640
const HEIGHT = 100
const TOP = 8
const BOTTOM = 96

const peakRate = computed(() => Math.max(props.currentRate, ...props.points.map(point => point.bytesPerSecond), 0))
/** An em dash while nothing ran in the shown time: there is no average then, and 0 would be one. */
const averageRate = computed(() => {
  const average = averageTransferRate(props.points)
  return average === null ? '—' : formatRate(average)
})
/** The limit in force now, which the label names; the line keeps what held at each moment. */
const currentLimit = computed(() => props.points.at(-1)?.limitBytesPerSecond ?? null)
/** The status bar's small chart draws no limit, so none may flatten its curve. */
const highestLimit = computed(() => props.compact ? 0 : Math.max(0, ...props.points.map(point => point.limitBytesPerSecond ?? 0)))
const scaleMaximum = computed(() => Math.max(1, peakRate.value * 1.08, highestLimit.value * 1.08))
function height(rate: number): number {
  return BOTTOM - rate / scaleMaximum.value * (BOTTOM - TOP)
}
const coordinates = computed(() => {
  if (!props.points.length) return []
  const last = props.points.at(-1)?.measuredAt ?? 0
  const first = last - HISTORY_WINDOW_MS
  return props.points.map(point => ({
    x: Math.max(0, Math.min(WIDTH, (point.measuredAt - first) / HISTORY_WINDOW_MS * WIDTH)),
    y: height(point.bytesPerSecond)
  }))
})
/**
 * The limit as a line of steps (RD-1730-07): level while it holds, a step where the schedule or
 * somebody changed it, a gap while there was none.
 */
const limitPath = computed(() => {
  if (props.compact) return ''
  const parts: string[] = []
  let before: number | null = null
  props.points.forEach((point, index) => {
    const limit = point.limitBytesPerSecond ?? null
    const x = (coordinates.value[index]?.x ?? 0).toFixed(1)
    if (before !== null) parts.push(`H ${x}`)
    if (limit !== null && limit !== before) parts.push(`${before === null ? `M ${x}` : 'V'} ${height(limit).toFixed(1)}`)
    before = limit
  })
  return parts.join(' ')
})
const lastCoordinate = computed(() => coordinates.value.at(-1))
const linePath = computed(() => coordinates.value
  .map((point, index) => `${index === 0 ? 'M' : 'L'} ${point.x.toFixed(1)} ${point.y.toFixed(1)}`)
  .join(' '))
const areaPath = computed(() => {
  const points = coordinates.value
  if (!points.length) return ''
  const first = points[0]
  const last = points.at(-1)
  return first && last ? `${linePath.value} L ${last.x.toFixed(1)} ${BOTTOM} L ${first.x.toFixed(1)} ${BOTTOM} Z` : ''
})
const accessibleLabel = computed(() => {
  const figures = {
    current: formatRate(props.currentRate),
    average: averageRate.value,
    peak: formatRate(peakRate.value)
  }
  return currentLimit.value === null
    ? t('common.chart.description', figures)
    : t('common.chart.description_limit', { ...figures, limit: formatRate(currentLimit.value) })
})
</script>

<template>
  <figure
    :class="props.compact ? 'h-6 w-full' : 'speed-history border border-muted bg-default p-4'"
    :title="props.compact ? accessibleLabel : undefined"
  >
    <figcaption v-if="!props.compact" class="mb-3 flex flex-wrap items-end justify-between gap-3">
      <div>
        <p class="eyebrow">{{ t('common.chart.title') }}</p>
        <p class="mt-1 text-sm text-muted">{{ t('common.chart.subtitle') }}</p>
      </div>
      <div class="flex flex-wrap items-baseline justify-end gap-x-4 gap-y-1 text-right">
        <span v-if="currentLimit !== null" class="inline-flex items-center gap-1.5 text-xs text-muted" data-testid="chart-limit">
          <!-- The line's own look beside its name, so neither the colour nor a legend has to explain it. -->
          <svg viewBox="0 0 16 4" class="h-1 w-4 shrink-0 text-warning" aria-hidden="true"><line x1="0" y1="2" x2="16" y2="2" stroke="currentColor" stroke-width="2" stroke-dasharray="5 3" /></svg>
          <span>{{ t('common.chart.limit') }} <span class="numeric text-toned">{{ formatRate(currentLimit) }}</span></span>
        </span>
        <span class="text-xs text-muted" data-testid="chart-average">{{ t('common.chart.average') }} <span class="numeric text-toned">{{ averageRate }}</span></span>
        <span class="text-xs text-muted">{{ t('common.chart.peak') }} <span class="numeric text-toned">{{ formatRate(peakRate) }}</span></span>
        <span class="numeric text-lg font-semibold text-highlighted">{{ formatRate(props.currentRate) }}</span>
      </div>
    </figcaption>

    <svg
      :viewBox="`0 0 ${WIDTH} ${HEIGHT}`"
      :class="props.compact ? 'h-full w-full overflow-hidden' : 'h-28 w-full overflow-visible'"
      role="img"
      :aria-label="accessibleLabel"
      preserveAspectRatio="none"
    >
      <defs>
        <linearGradient id="speed-history-area" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="var(--ui-primary)" stop-opacity="0.28" />
          <stop offset="100%" stop-color="var(--ui-primary)" stop-opacity="0.02" />
        </linearGradient>
      </defs>
      <g v-if="!props.compact" class="text-muted/50" stroke="currentColor" stroke-width="0.6" stroke-dasharray="3 5" vector-effect="non-scaling-stroke">
        <line v-for="ratio in [0, 0.5, 1]" :key="ratio" x1="0" :y1="TOP + (BOTTOM - TOP) * ratio" :x2="WIDTH" :y2="TOP + (BOTTOM - TOP) * ratio" />
      </g>
      <path v-if="areaPath" :d="areaPath" fill="url(#speed-history-area)" />
      <path v-if="linePath" :d="linePath" fill="none" stroke="var(--ui-primary)" :stroke-width="props.compact ? 1.5 : 2" vector-effect="non-scaling-stroke" />
      <path v-if="limitPath" :d="limitPath" fill="none" stroke="currentColor" class="text-warning" stroke-width="1.5" stroke-dasharray="6 4" vector-effect="non-scaling-stroke" data-testid="chart-limit-line" />
      <circle v-if="lastCoordinate && !props.compact" :cx="lastCoordinate.x" :cy="lastCoordinate.y" r="2.5" fill="var(--ui-primary)" vector-effect="non-scaling-stroke" />
      <line v-if="!props.compact" x1="0" :y1="BOTTOM" :x2="WIDTH" :y2="BOTTOM" stroke="currentColor" class="text-muted" stroke-width="0.8" vector-effect="non-scaling-stroke" />
    </svg>
    <div v-if="!props.compact" class="numeric mt-1 flex justify-between text-2xs text-muted" aria-hidden="true">
      <span>{{ t('common.chart.window_start') }}</span>
      <span>{{ t('common.chart.window_end') }}</span>
    </div>
  </figure>
</template>
