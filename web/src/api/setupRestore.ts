/**
 * Restoring a full backup into an installation nobody set up (RD-1720-06). Every step names its
 * attempt in a header; opening another one ends the one before. The passphrase goes into a request
 * body and nowhere else.
 */
import { api, responseError } from '@/api/client'
import type { RestoreMapping } from '@/api/fullRestore'
import type { SetupRestorePreview, SetupRestoreResult } from '@/api/types'

/** What a call answered: the payload, or the translated reason it did not, with its code. */
export type SetupAnswer<T> = { ok: true, data: T } | { ok: false, error: string, code: string | null }

/** An opened attempt. */
export interface SetupAttempt {
  id: string
  chunkLimit: number
}

function answer<T>(response: { data?: T, error?: unknown }): SetupAnswer<T> {
  if (response.data !== undefined) return { ok: true, data: response.data }
  const code = (response.error as { code?: string } | undefined)?.code ?? null
  return { ok: false, error: responseError(response), code }
}

const named = (attempt: string) => ({ 'x-setup-restore': attempt })

/** Opens an attempt; `size` when an archive of that many bytes is going to be uploaded. */
export async function openSetupRestore(size: number | null): Promise<SetupAnswer<SetupAttempt>> {
  const opened = answer(await api.POST('/api/v1/setup/restore', { body: { upload_size: size } }))
  if (!opened.ok) return opened
  return { ok: true, data: { id: opened.data.attempt, chunkLimit: opened.data.chunk_limit } }
}

/** Sends `file` chunk by chunk; `progress` hears the share sent so far. */
export async function uploadSetupArchive(
  attempt: SetupAttempt,
  file: Blob,
  progress: (share: number) => void
): Promise<SetupAnswer<null>> {
  let offset = 0
  progress(0)
  while (offset < file.size) {
    const chunk = file.slice(offset, offset + attempt.chunkLimit)
    const sent = answer(await api.PUT('/api/v1/setup/restore/upload', {
      params: { header: named(attempt.id), query: { offset } },
      body: chunk as never,
      bodySerializer: () => chunk,
      headers: { 'Content-Type': 'application/octet-stream' }
    }))
    if (!sent.ok) return sent
    offset = sent.data.size
    progress(offset / file.size)
  }
  return { ok: true, data: null }
}

/** Reads the uploaded archive, or the one at `path` on the service's machine. */
export async function previewSetupRestore(
  attempt: SetupAttempt,
  path: string | null,
  passphrase: string
): Promise<SetupAnswer<SetupRestorePreview>> {
  return answer(await api.POST('/api/v1/setup/restore/preview', {
    params: { header: named(attempt.id) },
    body: { path, passphrase }
  }))
}

/** Starts it; `newPassword` only for a backup that has none (`backup.setup_password_needed`). */
export async function startSetupRestore(
  attempt: SetupAttempt,
  passphrase: string,
  mappings: RestoreMapping[],
  newPassword: string | null
): Promise<SetupAnswer<SetupRestoreResult>> {
  return answer(await api.POST('/api/v1/setup/restore/start', {
    params: { header: named(attempt.id) },
    body: { passphrase, mappings, new_password: newPassword }
  }))
}

/** Ends the attempt with what was uploaded; an attempt left open goes by itself. */
export async function closeSetupRestore(attempt: SetupAttempt): Promise<void> {
  await api.DELETE('/api/v1/setup/restore', { params: { header: named(attempt.id) } })
}

/** `waiting` until the service that answers is the restarted one; then what became of the restore. */
export type RestoreOutcome = 'waiting' | 'rolled_back' | 'restored'

export async function setupRestoreOutcome(): Promise<RestoreOutcome> {
  const { data } = await api.GET('/api/v1/auth/status')
  if (!data || data.setup_restoring) return 'waiting'
  return data.restore_offered ? 'rolled_back' : 'restored'
}
