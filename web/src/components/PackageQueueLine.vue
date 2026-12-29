<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import type { PackageHold, PackageQueueState } from '@/composables/usePackageQueue'
import { formatPauseEnd } from '@/utils/format'

/**
 * What a package is doing, as an icon and a word under its file count (RD-1730-06): at work,
 * waiting with its place in the queue, or held with the reason. The sentence is the tooltip.
 */
const props = defineProps<{
  state: PackageQueueState
  /** The package's download window in words, for the package its closed window holds. */
  windowTitle?: string | undefined
}>()
const { t } = useI18n()

const HOLD_ICONS: Record<PackageHold, string> = {
  paused: 'i-lucide-pause',
  queue_paused: 'i-lucide-pause',
  start_after: 'i-lucide-alarm-clock',
  window: 'i-lucide-calendar-clock',
  schedule: 'i-lucide-calendar-clock',
  accounts: 'i-lucide-user-round-x',
  retry: 'i-lucide-rotate-cw'
}

const line = computed<{ icon: string, label: string, title: string }>(() => {
  const state = props.state
  switch (state.kind) {
    case 'loading': return { icon: 'i-lucide-arrow-down-to-line', label: t('downloads.queue_state.loading'), title: t('downloads.queue_state.loading_title') }
    case 'working': return { icon: 'i-lucide-cog', label: t('downloads.queue_state.working'), title: t('downloads.queue_state.working_title') }
    case 'waiting': return {
      icon: 'i-lucide-hourglass',
      label: t('downloads.queue_state.waiting', { place: state.place }),
      title: t('downloads.queue_state.waiting_title', { place: state.place, waiting: state.waiting })
    }
    case 'held': return { icon: HOLD_ICONS[state.reason], ...held(state.reason, formatPauseEnd(state.until), state.host ?? '') }
  }
})

/** The reason in the words the rest of the list has for it. */
function held(reason: PackageHold, time: string, host: string): { label: string, title: string } {
  switch (reason) {
    case 'paused': return { label: t('common.states.paused'), title: t('downloads.queue_state.paused_title') }
    case 'queue_paused': return { label: t('common.states.paused'), title: t('downloads.queue_state.queue_paused_title') }
    case 'start_after': return { label: t('downloads.start_after.glyph'), title: t('downloads.start_after.glyph_title', { time }) }
    case 'window': return { label: t('downloads.queue_state.window'), title: props.windowTitle ?? t('downloads.queue_state.window') }
    case 'schedule': return { label: t('downloads.schedule_pause.label_open'), title: t('downloads.schedule_pause.label_open') }
    case 'accounts': return { label: t('downloads.queue_state.accounts'), title: t('downloads.transfer.waiting_for_accounts', { host, time }) }
    case 'retry': return { label: t('downloads.queue_state.retry', { time }), title: t('downloads.transfer.next_attempt', { time }) }
  }
}
const atWork = computed(() => props.state.kind === 'loading' || props.state.kind === 'working')
</script>

<template>
  <span
    class="flex min-w-0 items-center gap-1 text-2xs"
    :class="atWork ? 'font-semibold text-primary' : 'text-muted'"
    :title="line.title"
    data-testid="package-queue-state"
    :data-queue-state="props.state.kind"
  >
    <UIcon :name="line.icon" class="size-3 shrink-0" />
    <span class="truncate">{{ line.label }}</span>
  </span>
</template>
