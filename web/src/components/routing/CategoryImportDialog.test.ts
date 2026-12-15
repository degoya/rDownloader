/**
 * Categories taken over from SABnzbd or NZBGet (RD-1590-04): the preview ticks what can be
 * created, skips a name that is taken, lets the person move a folder that lies on no storage root,
 * and the takeover sends the same file with the choices — a conflict merged when ticked.
 */
import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import common from '@/locales/en/common.json'
import downloads from '@/locales/en/downloads.json'
import routing from '@/locales/en/routing.json'
import server from '@/locales/en/server.json'
import { mountComponent } from '@/test/mount'

import CategoryImportDialog from './CategoryImportDialog.vue'

const calls = vi.hoisted(() => ({ preview: vi.fn(), take: vi.fn() }))

vi.mock('@/api/categoryImport', () => ({
  previewCategoryImport: calls.preview,
  importCategories: calls.take
}))

const ROOT = { id: 'root-1', name: 'Main', path: '/srv/downloads', is_default: true }

function candidate(key: string, overrides: Record<string, unknown> = {}) {
  return {
    key, name: key, source_folder: `/srv/downloads/${key}`, storage_root_id: 'root-1', relative_path: key,
    on_storage_root: true, postprocess_level: 'unpack', default_priority: null, script: null, status: 'ready',
    reason: null, hints: [], ignored: [], selected: true, existing: null, ...overrides
  }
}

const PREVIEW = {
  format: 'sabnzbd',
  categories: [
    candidate('*', { status: 'default_suggestion', selected: false, existing: { id: 'def', name: 'General', storage_root_id: 'root-1', relative_path: '', postprocess_level: null, default_priority: null } }),
    candidate('films', { default_priority: 'high', script: 'notify.py' }),
    candidate('tv', { status: 'conflict', selected: false, existing: { id: 'tv-here', name: 'TV', storage_root_id: 'root-1', relative_path: 'tv', postprocess_level: null, default_priority: null } }),
    candidate('far', { status: 'outside', on_storage_root: false, source_folder: '/mnt/far', hints: ['category_import.folder_outside'] }),
    candidate('nameless', { status: 'refused', selected: false, reason: 'category_import.name_missing' })
  ]
}

const modal = { UModal: { template: '<div><slot name="body" /><slot name="footer" /></div>' } }

function mountDialog() {
  return mountComponent(CategoryImportDialog, {
    messages: { common, downloads, routing, server },
    props: { open: true, 'onUpdate:open': vi.fn(), roots: [ROOT] },
    stubs: modal
  })
}

async function choose(): Promise<File> {
  const input = screen.getByTestId('category-import-file') as HTMLInputElement
  const file = new File(['[categories]'], 'sabnzbd.ini')
  Object.defineProperty(input, 'files', { value: [file], configurable: true })
  await fireEvent.change(input)
  return file
}

const create = (name: string) => routing.import.select.replace('{name}', name)
const merge = (name: string) => routing.import.select_merge.replace('{name}', name)

describe('CategoryImportDialog', () => {
  beforeEach(() => {
    calls.preview.mockReset().mockResolvedValue({ ok: true, data: PREVIEW })
    calls.take.mockReset().mockResolvedValue({ ok: true, data: { created: [{ id: 'n1', name: 'films' }], merged: [{ id: 'tv-here', name: 'TV' }], refused: [] } })
  })

  it('ticks what can be created, skips a taken name and names the script', async () => {
    mountDialog()
    const file = await choose()
    await waitFor(() => expect(calls.preview).toHaveBeenCalledWith(file))
    const films = await screen.findByRole('checkbox', { name: create('films') }) as HTMLInputElement
    expect(films.checked).toBe(true)
    expect((screen.getByRole('checkbox', { name: create('far') }) as HTMLInputElement).checked).toBe(true)
    expect((screen.getByRole('checkbox', { name: merge('tv') }) as HTMLInputElement).checked).toBe(false)
    expect((screen.getByRole('checkbox', { name: merge('*') }) as HTMLInputElement).checked).toBe(false)
    expect((screen.getByRole('checkbox', { name: create('nameless') }) as HTMLInputElement).disabled).toBe(true)
    expect(screen.getByText(server.codes['category_import.name_missing'])).toBeTruthy()
    expect(screen.getByText(server.codes['category_import.folder_outside'])).toBeTruthy()
    expect(screen.getByText(routing.import.script.replace('{script}', 'notify.py'))).toBeTruthy()
    expect(screen.getByText(routing.import.default_name)).toBeTruthy()
  })

  it('sends the same file with a moved folder and a merge', async () => {
    const view = mountDialog()
    const file = await choose()
    await fireEvent.click(await screen.findByRole('checkbox', { name: merge('tv') }))
    const path = screen.getByLabelText(routing.import.path.replace('{name}', 'far'))
    await fireEvent.update(path, 'moved/far')
    await fireEvent.click(screen.getByTestId('category-import-confirm'))
    await waitFor(() => expect(calls.take).toHaveBeenCalledWith(file, [
      { key: 'films', action: 'create' },
      { key: 'tv', action: 'merge' },
      { key: 'far', action: 'create', storage_root_id: 'root-1', relative_path: 'moved/far' }
    ]))
    expect(view.emitted('imported')?.[0]).toEqual([[{ id: 'n1', name: 'films' }, { id: 'tv-here', name: 'TV' }]])
    expect(await screen.findByTestId('category-import-done')).toBeTruthy()
  })

  it('shows a refused file by its code', async () => {
    calls.preview.mockResolvedValue({ ok: false, status: 400, message: { code: 'import.format_unknown', message: 'unknown' } })
    mountDialog()
    await choose()
    expect(await screen.findByText(server.codes['import.format_unknown'])).toBeTruthy()
    expect(screen.queryByTestId('category-import-confirm')).toBeNull()
  })
})
