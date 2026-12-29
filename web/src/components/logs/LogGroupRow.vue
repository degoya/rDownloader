<script setup lang="ts">
/**
 * Equal messages as one row (RD-1730-08): how many, from when to when, and the single entries
 * behind the chevron, each with its own fields and copy button.
 */
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import LogRecordRow from '@/components/logs/LogRecordRow.vue'
import { levelColor, type LogGroup } from '@/composables/useLogGrouping'
import { formatMoment } from '@/utils/format'

const props = defineProps<{ group: LogGroup }>()

const { t } = useI18n()
const open = ref(false)
const newest = computed(() => props.group.records[0]!)
const period = computed(() => {
  const first = formatMoment(props.group.first)
  const last = formatMoment(props.group.last)
  return first === last ? last : t('logs.group.period', { first, last })
})
const toggleLabel = computed(() => (open.value ? t('logs.group.collapse') : t('logs.group.expand')))
</script>

<template>
  <div class="flex flex-wrap items-start gap-x-3 gap-y-1" data-testid="log-group">
    <span class="numeric shrink-0 text-xs text-muted">{{ period }}</span>
    <UBadge :color="levelColor(newest.level)" variant="subtle" size="sm">{{ t(`logs.levels.${newest.level}`) }}</UBadge>
    <span class="numeric shrink-0 text-xs text-muted">{{ newest.component }}</span>
    <UBadge v-if="newest.code" color="neutral" variant="outline" size="sm" class="numeric">{{ newest.code }}</UBadge>
    <UBadge color="neutral" variant="soft" size="sm" class="numeric">{{ t('logs.group.count', { count: group.records.length }) }}</UBadge>
    <span class="order-last min-w-0 basis-full break-words text-sm text-highlighted md:order-none md:min-w-64 md:flex-1 md:basis-0" data-testid="log-message">{{ newest.message }}</span>
    <UCollapsible
      class="contents"
      :open="open"
      :ui="{ content: 'order-last basis-full' }"
      @update:open="open = !open"
    >
      <UButton
        class="ml-auto md:ml-0"
        size="xs"
        variant="ghost"
        color="neutral"
        :icon="open ? 'i-lucide-chevron-down' : 'i-lucide-chevron-right'"
        :aria-expanded="open"
        :aria-label="toggleLabel"
        :title="toggleLabel"
      />
      <template #content>
        <ul class="mt-2 divide-y divide-muted border-l border-muted pl-3" data-testid="log-group-entries">
          <li v-for="record in group.records" :key="record.id" class="py-2">
            <LogRecordRow :record="record" />
          </li>
        </ul>
      </template>
    </UCollapsible>
  </div>
</template>
