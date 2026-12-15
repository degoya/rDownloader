<script setup lang="ts">
import { useFileDialog } from '@vueuse/core'
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import type { AccountImportEntry, AccountImportResult, AccountImportStatus } from '@/api/types'
import { translateServerMessage } from '@/i18n/server'
import { accountFileInFolder, useAccountImport } from '@/composables/useAccountImport'

/**
 * *Import accounts…* under the accounts form (RD-1590-01): another program's account file, a
 * backup of its folder or the folder itself, read in the browser's upload and never written
 * to. A preview first, without any password; the chosen accounts are taken over with the same
 * file again. The setup wizard embeds the accounts card, so the button is there as well.
 */
/** `hideButton`: the setup wizard opens the dialog from its own button (RD-1590-03). */
defineProps<{ hideButton?: boolean }>()
const emit = defineEmits<{ imported: [] }>()

const { t } = useI18n()
const open = ref(false)
/** A folder is only read for its one account file; nothing else is sent. */
const folderDialog = useFileDialog({ directory: true, multiple: true, reset: true })
folderDialog.onChange(files => void pickFolder(Array.from(files ?? [])))
const { file, entries, selected, check, busy, error, results, created, skipped, failed, reset, choose, toggle, takeOver } = useAccountImport()

const STATUS_COLOR: Record<AccountImportStatus, 'success' | 'neutral' | 'warning' | 'error' | 'info'> = {
  importable: 'success',
  duplicate: 'neutral',
  no_provider: 'warning',
  needs_sign_in: 'warning',
  no_account_needed: 'info'
}

const importable = computed(() => entries.value.filter(entry => entry.status === 'importable').length)

function show(): void {
  reset()
  open.value = true
}

async function pickFile(chosen: File | File[] | null | undefined): Promise<void> {
  await choose(Array.isArray(chosen) ? chosen[0] ?? null : chosen ?? null)
}

async function pickFolder(files: File[]): Promise<void> {
  const found = accountFileInFolder(files)
  if (found) return choose(found)
  reset()
  error.value = t('network.account_import.folder_without_file')
}

function name(entry: AccountImportEntry): string {
  return entry.provider_name ?? entry.host
}

function resultLine(result: AccountImportResult): string {
  const entry = entries.value.find(candidate => candidate.entry === result.entry)
  const who = entry ? `${name(entry)}${entry.username ? ` (${entry.username})` : ''}` : String(result.entry)
  if (result.outcome === 'failed') {
    return t('network.account_import.result_failed', { who, reason: translateServerMessage({ code: result.code ?? '', message: result.code ?? '' }) })
  }
  if (result.outcome === 'skipped') {
    return t('network.account_import.result_skipped', { who, status: t(`network.account_import.status.${result.status}`) })
  }
  if (result.check) {
    return t(result.check.valid ? 'network.account_import.result_checked' : 'network.account_import.result_check_invalid', { who })
  }
  if (result.check_code) {
    return t('network.account_import.result_check_failed', { who, reason: translateServerMessage({ code: result.check_code, message: result.check_code }) })
  }
  return t('network.account_import.result_created', { who })
}

async function submit(): Promise<void> {
  if (await takeOver()) emit('imported')
}

defineExpose({ show })
</script>

<template>
  <div>
    <UButton
      v-if="!hideButton"
      icon="i-lucide-file-input"
      color="neutral"
      variant="outline"
      :label="t('network.account_import.open')"
      data-testid="account-import-open"
      @click="show"
    />
    <UModal
      v-model:open="open"
      :title="t('network.account_import.title')"
      :description="t('network.account_import.description')"
      :ui="{ content: 'max-w-3xl' }"
    >
      <template #body>
        <div class="space-y-4" data-testid="account-import-dialog">
          <UAlert v-if="error" color="error" role="alert" icon="i-lucide-circle-alert" :description="error" />
          <div class="flex flex-wrap items-center gap-3">
            <UFileUpload
              v-slot="{ open: pick }"
              :model-value="null"
              accept=".ejs,.jd2backup,.zip"
              reset
              :dropzone="false"
              data-testid="account-import-file"
              @update:model-value="pickFile"
            >
              <UButton
                icon="i-lucide-upload"
                color="neutral"
                variant="outline"
                :label="t('network.account_import.pick_file')"
                :loading="busy === 'preview'"
                @click="pick()"
              />
            </UFileUpload>
            <UButton
              icon="i-lucide-folder-open"
              color="neutral"
              variant="outline"
              :label="t('network.account_import.pick_folder')"
              :disabled="busy !== null"
              data-testid="account-import-folder"
              @click="folderDialog.open()"
            />
            <span v-if="file" class="text-sm text-toned">{{ file.name }}</span>
          </div>
          <p class="text-xs leading-5 text-muted">{{ t('network.account_import.privacy') }}</p>

          <section v-if="file && !busy && !results" class="space-y-3" data-testid="account-import-preview">
            <UEmpty v-if="!entries.length" :description="t('network.account_import.empty')" />
            <template v-else>
              <p class="text-sm text-toned">{{ t('network.account_import.found', { count: entries.length, importable }, entries.length) }}</p>
              <ul class="grid gap-1.5">
                <li
                  v-for="entry in entries"
                  :key="entry.entry"
                  class="grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-3 rounded-md border border-default px-3 py-2"
                  data-testid="account-import-entry"
                >
                  <UCheckbox
                    :model-value="selected.includes(entry.entry)"
                    :disabled="entry.status !== 'importable'"
                    :aria-label="t('network.account_import.choose', { who: name(entry) })"
                    @update:model-value="(value: boolean | 'indeterminate') => toggle(entry.entry, value === true)"
                  />
                  <div class="min-w-0">
                    <p class="truncate text-sm font-medium text-highlighted">{{ name(entry) }}</p>
                    <p class="truncate text-xs text-muted">
                      {{ entry.username || t('network.account_import.no_user') }}
                      <span v-if="!entry.enabled"> · {{ t('network.account_import.was_disabled') }}</span>
                    </p>
                  </div>
                  <UBadge :color="STATUS_COLOR[entry.status]" variant="subtle" :label="t(`network.account_import.status.${entry.status}`)" />
                </li>
              </ul>
              <USwitch v-model="check" :label="t('network.account_import.check')" />
            </template>
          </section>

          <section v-if="results" class="space-y-2" data-testid="account-import-results">
            <UAlert
              :color="failed ? 'warning' : 'success'"
              :description="t('network.account_import.summary', { created, skipped, failed })"
            />
            <ul class="grid gap-1 text-sm text-toned">
              <li v-for="result in results" :key="result.entry">{{ resultLine(result) }}</li>
            </ul>
          </section>
        </div>
      </template>
      <template #footer>
        <UButton color="neutral" variant="ghost" :label="t('network.account_import.close')" @click="open = false" />
        <UButton
          v-if="!results"
          icon="i-lucide-user-plus"
          :label="t('network.account_import.take_over', { count: selected.length }, selected.length)"
          :disabled="!selected.length || busy !== null"
          :loading="busy === 'import'"
          data-testid="account-import-submit"
          @click="submit"
        />
      </template>
    </UModal>
  </div>
</template>
