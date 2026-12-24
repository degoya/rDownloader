/**
 * RD-1650-11: a finished file takes the mirrors nobody needs any more with it, and the dialog
 * names how many before it is confirmed.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock, toastMock } from '@/test/mocks'
import { defineComponent, h, ref } from 'vue'

import { api } from '@/api/client'
import type { Download } from '@/api/types'
import { useTransfersStore } from '@/stores/transfers'
import { mountComponent, settle } from '@/test/mount'

import type { useQueueSelection } from './useQueueSelection'
import { useDownloadsActions } from './useDownloadsActions'

const dialog = vi.hoisted(() => ({ open: vi.fn((_props: { description: string }) => ({ result: Promise.resolve(true) })) }))

vi.mock('@nuxt/ui/composables', () => toastMock({ overlay: { open: (props: { description: string }) => dialog.open(props) } }))
vi.mock('@/api/client', () => apiClientMock({
  GET: vi.fn(async () => ({ data: [] })),
  POST: vi.fn(async () => ({ data: { affected: 1, errors: [], refusals: [] } })),
  DELETE: vi.fn(async () => ({ data: { code: 'download.removed', message: 'Removed' } }))
}))
vi.mock('@/composables/useEventStream', () => eventStreamMock())

const locales = import.meta.glob<{ default: Record<string, unknown> }>('../locales/{de,en,es,fr}/{common,downloads}.json', { eager: true })

function row(id: string, state: string, group: string | null = 'g', extra: object = {}): Download {
  return { id, state, package_id: 'p', mirror_group: group, file_name: 'a.bin', source: `https://${id}.example/a.bin`, ...extra } as unknown as Download
}

function mountActions(rows: Download[], selected: string[] = [], locale = 'en') {
  let actions: ReturnType<typeof useDownloadsActions> | null = null
  const selection = { selectedIds: ref(selected), clear: vi.fn() } as unknown as ReturnType<typeof useQueueSelection>
  const Harness = defineComponent({
    setup() {
      actions = useDownloadsActions({ selection, groups: ref([]), packageDownloads: () => [] })
      return () => h('div')
    }
  })
  const messages = {
    common: locales[`../locales/${locale}/common.json`]!.default,
    downloads: locales[`../locales/${locale}/downloads.json`]!.default
  }
  mountComponent(Harness, { messages, locale })
  const transfers = useTransfersStore()
  transfers.downloads = rows
  return { actions: actions! as ReturnType<typeof useDownloadsActions>, transfers }
}

const shown = (): string => dialog.open.mock.lastCall![0].description

describe('removing a finished file that has mirrors', () => {
  beforeEach(() => {
    dialog.open.mockClear()
    vi.mocked(api.POST).mockClear()
  })

  it('names the mirrors that go and takes them off the list', async () => {
    const handedOver = { last_error: { code: 'download.mirror_handover' } }
    const { actions, transfers } = mountActions([
      row('done', 'completed'), row('waits', 'skipped'), row('failed', 'failed'), row('cancelled', 'cancelled'),
      row('refused', 'blocked', 'g', handedOver), row('asks', 'blocked'), row('paused', 'paused'),
      row('other', 'skipped', 'h'), row('elsewhere', 'skipped', 'g', { package_id: 'q' })
    ])

    await actions.removeDownload('done')
    await settle()

    expect(shown()).toBe('Remove the entry from the download list? The finished file is kept. 4 mirrors that are no longer needed are removed with it.')
    expect(transfers.downloads.map(download => download.id)).toEqual(['asks', 'paused', 'other', 'elsewhere'])
  })

  it('says nothing about mirrors for an unfinished file, or one without any', async () => {
    const { actions } = mountActions([row('open', 'paused'), row('waits', 'skipped'), row('single', 'completed', null), row('plain', 'skipped', null)])

    await actions.removeDownload('open')
    expect(shown()).not.toContain('mirror')
    await actions.removeDownload('single')
    expect(shown()).not.toContain('mirror')
  })

  it('counts for a selection only the mirrors that are not selected, and leaves them to the server', async () => {
    const { actions } = mountActions([row('done', 'completed'), row('chosen', 'skipped'), row('waits', 'skipped')], ['done', 'chosen'])

    await actions.bulkRemove()
    await settle()

    expect(shown()).toContain('Remove 2 files from the download list?')
    expect(shown()).toContain(' 1 mirror that is no longer needed is removed with it.')
    expect(vi.mocked(api.POST).mock.calls.map(call => (call as unknown as [string, { body: unknown }])[1].body))
      .toEqual([{ ids: ['done'], action: 'remove' }])
  })

  it.each([
    ['de', '2 nicht mehr benötigte Mirrors werden mit entfernt.'],
    ['es', 'También se quitan 2 espejos que ya no hacen falta.'],
    ['fr', '2 miroirs devenus inutiles sont également retirés.']
  ])('says so in %s', async (locale, text) => {
    const { actions } = mountActions([row('done', 'completed'), row('b', 'skipped'), row('c', 'skipped')], [], locale)

    await actions.removeDownload('done')

    expect(shown()).toContain(text)
  })
})
