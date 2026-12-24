<script setup lang="ts">
/**
 * The filters of a subscription the form has no field for (RD-1650-30): set through REST or MCP,
 * they decide what arrives, so the form names them with their values. Nothing without one.
 */
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import type { Subscription } from '@/api/types'
import { formatDuration, formatMoment } from '@/utils/format'

const props = defineProps<{ filters?: Subscription['filters'] }>()

const { t } = useI18n()

const active = computed(() => {
  const { languages, min_duration_seconds: min, max_duration_seconds: max, published_after: after, min_height: height } = props.filters ?? {}
  return [
    languages?.length ? t('subscriptions.api_filters.languages', { value: languages.join(', ') }) : '',
    min ? t('subscriptions.api_filters.min_duration', { value: formatDuration(min) }) : '',
    // A bound of zero lets nothing with a length through, so it is named too.
    max != null ? t('subscriptions.api_filters.max_duration', { value: formatDuration(max) || '0:00' }) : '',
    after ? t('subscriptions.api_filters.published_after', { value: formatMoment(after) }) : '',
    height ? t('subscriptions.api_filters.min_height', { value: height }) : ''
  ].filter(Boolean)
})
</script>

<template>
  <p v-if="active.length" class="text-xs text-muted" data-testid="subscription-api-filters">
    {{ t('subscriptions.api_filters.note', { filters: active.join(' · ') }) }}
  </p>
</template>
