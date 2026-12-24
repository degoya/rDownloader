<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import type { CollisionPolicy } from '@/api/storage'

const props = defineProps<{
  /** Names of the files the reset applies to, in queue order. */
  files: string[]
  /** Whether the selection contains at least one finished download. */
  hasCompleted: boolean
  /** The collision rule of the finished files' package; `null` when several rules may apply. */
  policy?: CollisionPolicy | null
}>()

const emit = defineEmits<{
  close: [result: { confirmed: boolean, deleteFiles: boolean }]
}>()

const { t } = useI18n()
/** Deliberately off: the finished file is often the only copy that exists. */
const deleteFiles = ref(false)
/** What switching it on costs, and what the collision rule does with the finished file otherwise. */
const deleteHint = computed(() => {
  const rule = (policy: CollisionPolicy): string => t(`downloads.collision.policies.${policy}`)
  const kept = props.policy
    ? t(`downloads.reset.keep.${props.policy}`, { rule: rule(props.policy) })
    : t('downloads.reset.keep.several', { rename: rule('rename'), overwrite: rule('overwrite'), skip: rule('skip') })
  return `${t('downloads.reset.delete_files_hint')} ${kept}`
})
const SHOWN = 8
const shown = computed(() => props.files.slice(0, SHOWN))
const overflow = computed(() => Math.max(0, props.files.length - SHOWN))
</script>

<template>
  <UModal
    :title="t('downloads.reset.title', { count: props.files.length }, props.files.length)"
    :description="t('downloads.reset.description')"
    :close="{ onClick: () => emit('close', { confirmed: false, deleteFiles: false }) }"
  >
    <template #body>
      <ul class="max-h-48 space-y-0.5 overflow-y-auto text-sm text-toned">
        <li v-for="name in shown" :key="name" class="truncate" :title="name">{{ name }}</li>
        <li v-if="overflow" class="text-muted">{{ t('downloads.reset.more_files', { count: overflow }, overflow) }}</li>
      </ul>
      <UCheckbox
        v-if="props.hasCompleted"
        v-model="deleteFiles"
        class="mt-4"
        color="error"
        :label="t('downloads.reset.delete_files')"
        :description="deleteHint"
      />
    </template>
    <template #footer>
      <UButton
        :label="t('common.actions.cancel')"
        color="neutral"
        variant="outline"
        @click="emit('close', { confirmed: false, deleteFiles: false })"
      />
      <UButton
        :label="t('downloads.reset.confirm')"
        icon="i-lucide-rotate-ccw"
        color="error"
        @click="emit('close', { confirmed: true, deleteFiles })"
      />
    </template>
  </UModal>
</template>
