/**
 * Categories taken over from SABnzbd or NZBGet, and a category's default priority (RD-1590-04).
 *
 * The preview and the takeover each send the file the person chose; the takeover adds the
 * choices. Through the shared coded `call`, so a refusal keeps its code. The types are written by
 * hand until `scripts/api-contract.sh` regenerates the schema; the paths are cast for the same
 * reason.
 */
import type { Category, DownloadPriority, PostprocessLevel } from './types'
import { call, type CallPath } from './call'

export type CategoryImportStatus = 'ready' | 'outside' | 'conflict' | 'default_suggestion' | 'refused'
export type CategoryImportAction = 'create' | 'merge'

/** A category with the field the regenerated schema will carry. */
export type CategoryWithPriority = Category & { default_priority?: DownloadPriority | null }

/** The category here an imported one meets. */
export interface CategoryImportExisting {
  id: string
  name: string
  storage_root_id: string
  relative_path: string
  postprocess_level: PostprocessLevel | null
  default_priority: DownloadPriority | null
}

/** One category of the file as it would be created here. */
export interface CategoryImportCandidate {
  key: string
  name: string
  source_folder: string | null
  storage_root_id: string | null
  relative_path: string
  on_storage_root: boolean
  postprocess_level: PostprocessLevel | null
  default_priority: DownloadPriority | null
  script: string | null
  status: CategoryImportStatus
  reason: string | null
  hints: string[]
  ignored: string[]
  selected: boolean
  existing: CategoryImportExisting | null
}

export interface CategoryImportPreview {
  format: 'sabnzbd' | 'nzbget'
  categories: CategoryImportCandidate[]
}

export interface CategoryImportChoice {
  key: string
  action: CategoryImportAction
  storage_root_id?: string
  relative_path?: string
}

export interface CategoryImportOutcome {
  created: CategoryWithPriority[]
  merged: CategoryWithPriority[]
  refused: { key: string, code: string }[]
}

const PREVIEW_PATH = '/api/v1/category-import/preview' as CallPath
const IMPORT_PATH = '/api/v1/category-import' as CallPath

function form(file: File, categories?: CategoryImportChoice[]): FormData {
  const body = new FormData()
  body.append('file', file)
  if (categories) body.append('choices', JSON.stringify({ categories }))
  return body
}

/** What the file would bring over; changes nothing. */
export const previewCategoryImport = (file: File) =>
  call<CategoryImportPreview>('POST', PREVIEW_PATH, form(file))

/** Creates or merges the chosen categories, reading the same file again. */
export const importCategories = (file: File, categories: CategoryImportChoice[]) =>
  call<CategoryImportOutcome>('POST', IMPORT_PATH, form(file, categories))

/** Sets or removes (`null`) the priority a new package of the category gets without its own. */
export const setCategoryDefaultPriority = (id: string, priority: DownloadPriority | null) =>
  call<{ category_id: string, default_priority: DownloadPriority | null }>(
    'PUT',
    `/api/v1/categories/${id}/default-priority` as CallPath,
    { default_priority: priority }
  )
