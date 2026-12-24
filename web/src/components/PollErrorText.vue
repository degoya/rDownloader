<script setup lang="ts">
/**
 * A stored poll error wherever one is listed (RD-1650-24): the sentence in the chosen language,
 * and under it, where no code is known, what the service or the tool itself said.
 */
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import { pollError } from '@/utils/pollError'

const props = defineProps<{
  /** The stored error: a stable code, or the raw text of what failed. */
  error: string
}>()
const { t } = useI18n()
const shown = computed(() => pollError(props.error))
</script>

<template>
  <span class="min-w-0">
    <span>{{ shown.text }}</span>
    <span v-if="shown.detail" class="block break-words text-muted" data-testid="poll-error-detail">{{ t('common.errors.raw_detail', { detail: shown.detail }) }}</span>
  </span>
</template>
