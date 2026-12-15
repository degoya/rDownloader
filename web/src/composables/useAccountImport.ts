import { computed, ref } from 'vue'

import { api, responseError } from '@/api/client'
import type { AccountImportEntry, AccountImportResult } from '@/api/types'

/** The account file's name in the program's `cfg/` folder. */
export const ACCOUNT_FILE_NAME = 'org.jdownloader.settings.AccountSettings.accounts.ejs'

/**
 * The account file among the files of a chosen folder: the program's folder or its `cfg/`.
 * Only that one file is sent; the rest of the folder never leaves the browser.
 */
export function accountFileInFolder(files: readonly File[]): File | null {
  return files.find((file) => {
    const path = (file.webkitRelativePath || file.name).replaceAll('\\', '/')
    return path === ACCOUNT_FILE_NAME || path.endsWith(`cfg/${ACCOUNT_FILE_NAME}`)
  }) ?? null
}

/**
 * Accounts taken over from another program's account file (RD-1590-01), in two steps: the
 * preview, then the import of the chosen entries with the same file again. The service keeps
 * nothing in between, and no password ever comes back to the browser.
 */
export function useAccountImport() {
  const file = ref<File | null>(null)
  const entries = ref<AccountImportEntry[]>([])
  const selected = ref<number[]>([])
  const check = ref(true)
  const busy = ref<'preview' | 'import' | null>(null)
  const error = ref<string | null>(null)
  const results = ref<AccountImportResult[] | null>(null)

  const created = computed(() => results.value?.filter(result => result.outcome === 'created').length ?? 0)
  const skipped = computed(() => results.value?.filter(result => result.outcome === 'skipped').length ?? 0)
  const failed = computed(() => results.value?.filter(result => result.outcome === 'failed').length ?? 0)

  function reset(): void {
    file.value = null
    entries.value = []
    selected.value = []
    error.value = null
    results.value = null
  }

  /** Reads the chosen file and shows what is in it. */
  async function choose(chosen: File | null): Promise<void> {
    reset()
    if (!chosen) return
    file.value = chosen
    busy.value = 'preview'
    const body = new FormData()
    body.append('file', chosen)
    const response = await api.POST('/api/v1/accounts/import/preview', { body: body as never })
    busy.value = null
    if (!response.data) {
      error.value = responseError(response)
      file.value = null
      return
    }
    entries.value = response.data.entries
    selected.value = response.data.entries.filter(entry => entry.selected).map(entry => entry.entry)
  }

  function toggle(entry: number, on: boolean): void {
    selected.value = on
      ? [...selected.value.filter(other => other !== entry), entry].sort((a, b) => a - b)
      : selected.value.filter(other => other !== entry)
  }

  /** Takes the chosen accounts over; true when at least one was created. */
  async function takeOver(): Promise<boolean> {
    if (!file.value || !selected.value.length) return false
    busy.value = 'import'
    error.value = null
    const body = new FormData()
    body.append('file', file.value)
    body.append('entries', JSON.stringify(selected.value))
    body.append('check', check.value ? 'true' : 'false')
    const response = await api.POST('/api/v1/accounts/import', { body: body as never })
    busy.value = null
    if (!response.data) {
      error.value = responseError(response)
      return false
    }
    results.value = response.data.results
    return created.value > 0
  }

  return { file, entries, selected, check, busy, error, results, created, skipped, failed, reset, choose, toggle, takeOver }
}
