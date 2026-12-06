<script setup lang="ts">
import { ref } from 'vue'
import { useI18n } from 'vue-i18n'

const props = defineProps<{
  /** The dialog's title, also the confirm button's label: one package or several. */
  title: string
  /** What the deletion does by default: cancels, deletes incomplete files, keeps finished ones. */
  description: string
  /** Several packages, which the hint below the checkbox names in the plural. */
  several: boolean
}>()

const emit = defineEmits<{
  close: [result: { confirmed: boolean, deleteFiles: boolean }]
}>()

const { t } = useI18n()
/** Deliberately off: the finished file is often the only copy that exists (RD-1530-02). */
const deleteFiles = ref(false)
</script>

<template>
  <UModal
    :title="props.title"
    :description="props.description"
    :close="{ onClick: () => emit('close', { confirmed: false, deleteFiles: false }) }"
  >
    <template #body>
      <UCheckbox
        v-model="deleteFiles"
        color="error"
        :label="t('downloads.confirm.delete_package_files')"
        :description="t(props.several ? 'downloads.confirm.delete_packages_files_hint' : 'downloads.confirm.delete_package_files_hint')"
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
        :label="props.title"
        icon="i-lucide-trash-2"
        color="error"
        @click="emit('close', { confirmed: true, deleteFiles })"
      />
    </template>
  </UModal>
</template>
