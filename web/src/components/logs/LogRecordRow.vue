<script setup lang="ts">
/**
 * One entry of the log: its line, its fields behind the chevron, and the button that copies it.
 *
 * The copy is the text the service made for passing on (`copy_text`, RD-1730-08), redacted like
 * the diagnostic bundle, never the row put together here: the row shows this machine's own file
 * and server names, and a copied entry ends up in a forum.
 */
import { computed, onBeforeUnmount, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import type { LogRecord } from '@/api/types'
import { useCopy } from '@/composables/useCopy'
import { levelColor } from '@/composables/useLogGrouping'
import { formatMoment } from '@/utils/format'

const props = defineProps<{ record: LogRecord }>()

const { t } = useI18n()
const copyText = useCopy()
const open = ref(false)
const copied = ref(false)
let reset: ReturnType<typeof setTimeout> | undefined

const hasFields = computed(() => Object.keys(props.record.fields).length > 0)
const copyLabel = computed(() => (copied.value ? t('common.copy.copied') : t('logs.list.copy')))

async function copy(): Promise<void> {
  if (!props.record.copy_text || !(await copyText(props.record.copy_text))) return
  copied.value = true
  clearTimeout(reset)
  reset = setTimeout(() => { copied.value = false }, 2000)
}

onBeforeUnmount(() => clearTimeout(reset))
</script>

<template>
  <!-- Below md the message takes a line of its own under the meta line: inline it was
       left ~60 px on a phone and wrapped letter by letter. The buttons stay at
       the end of the meta line there. -->
  <div class="flex flex-wrap items-start gap-x-3 gap-y-1">
    <span class="numeric shrink-0 text-xs text-muted">{{ formatMoment(record.recorded_at) }}</span>
    <UBadge :color="levelColor(record.level)" variant="subtle" size="sm">{{ t(`logs.levels.${record.level}`) }}</UBadge>
    <span class="numeric shrink-0 text-xs text-muted">{{ record.component }}</span>
    <UBadge v-if="record.code" color="neutral" variant="outline" size="sm" class="numeric">{{ record.code }}</UBadge>
    <UBadge v-if="record.correlation_id" color="neutral" variant="soft" size="sm" class="numeric" :title="t('logs.filters.correlation')">{{ record.correlation_id }}</UBadge>
    <span class="order-last min-w-0 basis-full break-words text-sm text-highlighted md:order-none md:min-w-64 md:flex-1 md:basis-0" data-testid="log-message">{{ record.message }}</span>
    <UButton
      v-if="record.copy_text"
      class="ml-auto md:ml-0"
      size="xs"
      variant="ghost"
      :color="copied ? 'success' : 'neutral'"
      :icon="copied ? 'i-lucide-copy-check' : 'i-lucide-copy'"
      :aria-label="copyLabel"
      :title="copyLabel"
      data-testid="log-copy"
      @click="copy"
    />
    <!-- The fields are the row's last line, after the message even where it moves down (`design.md`, *Opening and closing*). -->
    <UCollapsible
      v-if="hasFields"
      class="contents"
      :open="open"
      :ui="{ content: 'order-last basis-full' }"
      @update:open="open = !open"
    >
      <UButton
        size="xs"
        variant="ghost"
        color="neutral"
        :icon="open ? 'i-lucide-chevron-down' : 'i-lucide-chevron-right'"
        :aria-expanded="open"
        :aria-label="open ? t('logs.list.collapse') : t('logs.list.expand')"
        :title="open ? t('logs.list.collapse') : t('logs.list.expand')"
      />
      <template #content>
        <dl class="mt-1 grid gap-x-4 gap-y-1 text-xs sm:grid-cols-[auto_1fr]" data-testid="log-fields">
          <template v-for="(value, name) in record.fields" :key="name">
            <dt class="numeric text-muted">{{ name }}</dt>
            <dd class="numeric break-all text-highlighted">{{ value }}</dd>
          </template>
        </dl>
      </template>
    </UCollapsible>
  </div>
</template>
