/**
 * Usenet servers taken over from SABnzbd or NZBGet (RD-1590-02): the preview and the takeover,
 * both with the file the person chose. Nothing of the file stays in the browser between the two
 * beyond the `File` itself, and no answer carries a password.
 *
 * Through the shared coded `call`, so a refusal keeps its code (`import.too_large`, …). The types
 * are written by hand until `scripts/api-contract.sh` regenerates the schema; the paths are cast
 * for the same reason.
 */
import type { UsenetServer } from './types'
import { call, type CallPath } from './call'

export type UsenetImportStatus = 'ready' | 'exists' | 'incomplete' | 'refused'

/** One server of the file as it would be created here. */
export interface UsenetImportCandidate {
  key: string
  name: string
  host: string
  port: number
  tls: boolean
  username: string | null
  has_password: boolean
  max_connections: number
  priority: number
  enabled: boolean
  quota_bytes: number | null
  status: UsenetImportStatus
  reason: string | null
  hints: string[]
  ignored: string[]
  selected: boolean
  existing_id: string | null
}

export interface UsenetImportPreview {
  format: 'sabnzbd' | 'nzbget'
  servers: UsenetImportCandidate[]
}

export interface UsenetImportOutcome {
  created: UsenetServer[]
  refused: { key: string, code: string }[]
}

const PREVIEW_PATH = '/api/v1/usenet/server-import/preview' as CallPath
const IMPORT_PATH = '/api/v1/usenet/server-import' as CallPath

function form(file: File, keys?: string[]): FormData {
  const body = new FormData()
  body.append('file', file)
  if (keys) body.append('choices', JSON.stringify({ keys }))
  return body
}

/** What the file would bring over; changes nothing. */
export const previewUsenetImport = (file: File) =>
  call<UsenetImportPreview>('POST', PREVIEW_PATH, form(file))

/** Creates the servers named by `keys`, reading the same file again. */
export const importUsenetServers = (file: File, keys: string[]) =>
  call<UsenetImportOutcome>('POST', IMPORT_PATH, form(file, keys))
