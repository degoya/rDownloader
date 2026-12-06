/**
 * Deleting packages from the Downloads view (RD-1530-02): the dialog asks whether the finished
 * files go from disk too, and what it answers is what the server receives as `delete_files`.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock, toastMock } from '@/test/mocks'
import { defineComponent, h, ref } from 'vue'

import { api } from '@/api/client'
import type { DownloadPackage } from '@/api/types'
import downloads from '@/locales/en/downloads.json'
import { useTransfersStore } from '@/stores/transfers'
import { mountComponent, settle } from '@/test/mount'

import type { useQueueSelection } from './useQueueSelection'
import { useDownloadsActions } from './useDownloadsActions'

/** The package dialog as the overlay opens it: what it was shown, and what it answers. */
const dialog = vi.hoisted(() => {
  const state = { answer: { confirmed: true, deleteFiles: false } as unknown, open: vi.fn() }
  state.open.mockImplementation(() => ({ result: Promise.resolve(state.answer) }))
  return state
})

vi.mock('@nuxt/ui/composables', () => toastMock({ overlay: { open: (props: unknown) => dialog.open(props) } }))
vi.mock('@/api/client', () => apiClientMock({
  GET: vi.fn(async () => ({ data: [] })),
  POST: vi.fn(async () => ({ data: { code: 'package.bulk_removed', message: 'Removed' } })),
  responseError: vi.fn(() => 'refused'),
  errorMessage: vi.fn(),
  resultMessage: vi.fn(() => 'Done')
}))
vi.mock('@/composables/useEventStream', () => eventStreamMock())

function mountActions(selected: string[] = []) {
  let actions: ReturnType<typeof useDownloadsActions> | null = null
  const selection = { fullySelectedPackageIds: ref(selected), clear: vi.fn() } as unknown as ReturnType<typeof useQueueSelection>
  const Harness = defineComponent({
    setup() {
      actions = useDownloadsActions({ selection, groups: ref([]), packageDownloads: () => [] })
      return () => h('div')
    }
  })
  mountComponent(Harness, { messages: { downloads } })
  const transfers = useTransfersStore()
  transfers.packages = [{ id: 'p1', name: 'Show' }, { id: 'p2', name: 'Film' }] as unknown as DownloadPackage[]
  return actions! as ReturnType<typeof useDownloadsActions>
}

function deleteBodies(): unknown[] {
  return (vi.mocked(api.POST).mock.calls as unknown as [string, { body: unknown }][])
    .filter(([path]) => path === '/api/v1/packages/delete')
    .map(([, init]) => init.body)
}

describe('deleting packages from the Downloads view', () => {
  beforeEach(() => {
    vi.mocked(api.POST).mockClear()
    dialog.open.mockClear()
  })

  it('keeps the finished files when the box stays off, the dialog\'s default', async () => {
    dialog.answer = { confirmed: true, deleteFiles: false }
    const actions = mountActions()

    await actions.deletePackage('p1')
    await settle()

    expect(dialog.open).toHaveBeenCalledWith({
      title: downloads.confirm.delete_package_title,
      description: 'Remove “Show” from the download list? Active downloads are cancelled and incomplete files deleted; finished files stay in the destination folder.',
      several: false
    })
    expect(deleteBodies()).toEqual([{ ids: ['p1'], force: false, delete_files: false }])
  })

  it('sends delete_files when the box was ticked, for one package and for several', async () => {
    dialog.answer = { confirmed: true, deleteFiles: true }
    const actions = mountActions(['p1', 'p2'])

    await actions.deletePackage('p1')
    await actions.bulkDeletePackages()
    await settle()

    expect(dialog.open).toHaveBeenLastCalledWith(expect.objectContaining({ title: downloads.confirm.delete_packages_title, several: true }))
    expect(deleteBodies()).toEqual([
      { ids: ['p1'], force: false, delete_files: true },
      { ids: ['p1', 'p2'], force: false, delete_files: true }
    ])
  })

  it('deletes nothing when the dialog is cancelled', async () => {
    dialog.answer = { confirmed: false, deleteFiles: false }
    const actions = mountActions(['p1'])

    await actions.deletePackage('p1')
    await actions.bulkDeletePackages()
    await settle()

    expect(deleteBodies()).toEqual([])
  })
})
