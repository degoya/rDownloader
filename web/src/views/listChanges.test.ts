/**
 * What the two long lists do when their rows or their selection change (RD-1650-14): the export of
 * ticked links, a list that grows while it is mounted, and the pulldowns of the selection bar.
 */
import Select from '@nuxt/ui/components/Select.vue'
import { fireEvent, waitFor, within } from '@testing-library/vue'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock, toastMock } from '@/test/mocks'
import type { Component } from 'vue'

import { api } from '@/api/client'
import type { CollectorPackage, Download, DownloadPackage, LinkCandidate } from '@/api/types'
import downloads from '@/locales/en/downloads.json'
import linkgrabber from '@/locales/en/linkgrabber.json'
import torrent from '@/locales/en/torrent.json'
import { useCollectorStore } from '@/stores/collector'
import { useTransfersStore } from '@/stores/transfers'
import { renderedKeys, stubListLayout } from '@/test/listLayout'
import { listViewStubs, mountComponent, settle } from '@/test/mount'

import DownloadsView from './DownloadsView.vue'
import LinkGrabberView from './LinkGrabberView.vue'

const saved = vi.hoisted(() => [] as { blob: Blob, name: string }[])
vi.mock('@/utils/jsonFile', async importOriginal => ({
  ...await importOriginal<typeof import('@/utils/jsonFile')>(),
  downloadBlob: (blob: Blob, name: string) => saved.push({ blob, name })
}))
vi.mock('@/api/client', () => apiClientMock({
  GET: vi.fn(async () => ({ data: [] })),
  POST: vi.fn(async () => ({ data: undefined })),
  PATCH: vi.fn(async () => ({ data: undefined }))
}))
// The export dialog answers with a format, every other dialog with the same truthy value.
vi.mock('@nuxt/ui/composables', () => toastMock({ answer: { format: 'rdlinks', passphrase: '' } }))
vi.mock('vue-router', async importOriginal => ({
  ...await importOriginal<typeof import('vue-router')>(),
  useRoute: () => ({ path: '/', hash: '', query: {} }),
  useRouter: () => ({ replace: vi.fn(async () => undefined), push: vi.fn() })
}))
// Blanks inside the one real Nuxt UI select.
vi.mock('@nuxt/ui/components/Icon.vue', () => ({ default: { template: '<span />' } }))
vi.mock('@nuxt/ui/components/Avatar.vue', () => ({ default: { template: '<span />' } }))
vi.mock('@nuxt/ui/components/Chip.vue', () => ({ default: { template: '<span />' } }))
vi.mock('@/composables/useEventStream', () => eventStreamMock())

const stubs = {
  ...listViewStubs,
  UPopover: { template: '<div><slot /><slot name="content" /></div>' },
  UKbd: true, IndexerReviewList: true, IndexerSearchDrawer: true, SiteRulePickPanel: true, NzbHistoryModal: true,
  DirectAddModal: true, QueueSummary: true, PostprocessQueue: true,
  PowerCountdownAlert: true, StorageCapacityAlert: true, TorrentKillSwitchAlert: true, CollisionPromptsAlert: true
}

/** `sizes[n]` links in package n. */
function seedLinkGrabber(sizes: number[]): void {
  const store = useCollectorStore()
  store.packages = sizes.map((_, index) => ({
    id: `pkg-${index}`, name: `Collected ${index}`, priority: 'normal', created_at: '2026-09-01T10:00:00Z', position: index
  }) as unknown as CollectorPackage)
  store.candidates = sizes.flatMap((size, pkg) => Array.from({ length: size }, (_, index) => ({
    id: `row-${pkg}-${index}`, batch_id: 'batch-1', package_id: `pkg-${pkg}`, url: `https://files.example.com/${pkg}/${index}.bin`,
    file_name: `link-${pkg}-${index}.bin`, state: 'online', created_at: '2026-09-01T10:00:00Z', priority: 'normal', position: index
  }) as unknown as LinkCandidate))
}

function seedDownloads(sizes: number[]): void {
  const store = useTransfersStore()
  store.packages = sizes.map((_, index) => ({
    id: `pkg-${index}`, name: `Package ${index}`, destination: '/d', priority: 'normal', created_at: '2026-09-01T10:00:00Z', kind: 'http'
  }) as unknown as DownloadPackage)
  store.downloads = sizes.flatMap((size, pkg) => Array.from({ length: size }, (_, index) => ({
    id: `row-${pkg}-${index}`, package_id: `pkg-${pkg}`, file_name: `file-${pkg}-${index}.bin`, url: `https://files.example.com/${pkg}/${index}`,
    state: 'queued', kind: 'http', committed_bytes: '0', total_bytes: '10', created_at: '2026-09-01T10:00:00Z', priority: 'normal', position: index
  }) as unknown as Download))
}

function mountView(view: Component, replaced: Record<string, unknown> = {}) {
  return mountComponent(view, { messages: { downloads, linkgrabber, torrent }, stubs: { ...stubs, ...replaced }, keepPinia: true })
}

/** Ticks or unticks a row through its own checkbox. */
async function tick(container: Element, key: string): Promise<void> {
  const box = container.querySelector(`[data-row-key="${key}"] input[type="checkbox"]`)
  if (!box) throw new Error(`no checkbox for ${key}`)
  await fireEvent.click(box)
  await settle()
}

beforeEach(() => {
  setActivePinia(createPinia())
  localStorage.clear()
  // The queue's packages start closed; every row has to be in the list.
  localStorage.setItem('rdownloader-open-packages', JSON.stringify(['pkg-0', 'pkg-1', 'pkg-2']))
  saved.length = 0
  vi.mocked(api.POST).mockClear()
})
afterEach(() => {
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('exporting ticked links from the LinkGrabber', () => {
  it('saves the file with the links\' packages, each once and in the order of the list', async () => {
    const file = new Blob(['{}'])
    vi.mocked(api.POST).mockImplementation((async (path: string) => path === '/api/v1/packages/export'
      ? { data: file, response: new Response(null, { headers: { 'content-disposition': 'attachment; filename="links.rdlinks"', 'x-rd-export-links': '5' } }) }
      : { data: undefined }) as unknown as typeof api.POST)
    seedLinkGrabber([2, 2, 3])
    const { container, getByTestId } = mountView(LinkGrabberView)
    await settle()
    for (const key of ['link:row-2-1', 'link:row-0-0', 'link:row-2-0']) await tick(container, key)

    await fireEvent.click(getByTestId('bulk-export'))
    await waitFor(() => expect(saved).toEqual([{ blob: file, name: 'links.rdlinks' }]))

    const calls = vi.mocked(api.POST).mock.calls as unknown as [string, { body: Record<string, unknown> }][]
    expect(calls.find(([path]) => path === '/api/v1/packages/export')?.[1].body).toMatchObject({ collector_package_ids: ['pkg-0', 'pkg-2'], package_ids: [], download_ids: [] })
  })

  it('says that whole packages are exported while some of their links are not ticked', async () => {
    seedLinkGrabber([2, 1])
    const { container, getByTestId } = mountView(LinkGrabberView)
    await settle()
    const title = () => getByTestId('bulk-export').getAttribute('title')

    await tick(container, 'link:row-1-0')
    expect(title()).toBe('Export')
    await tick(container, 'link:row-0-0')
    expect(title()).toBe('Exports the whole packages, including links that are not ticked')
    // A link already queued is not in the file, so it is none the tooltip speaks of.
    const store = useCollectorStore()
    store.candidates = store.candidates.map(link => link.id === 'row-0-1' ? { ...link, state: 'enqueued' } : link)
    await settle()
    expect(title()).toBe('Export')
  })
})

describe.each([
  ['LinkGrabber', LinkGrabberView, seedLinkGrabber, 'link'],
  ['Downloads', DownloadsView, seedDownloads, 'file']
] as const)('%s while its rows and its selection change', (_name, view, seed, kind) => {
  it('fills the visible area after growing from 5 to 200 rows, without a scroll', async () => {
    const layout = stubListLayout(880)
    seed([4])
    const { container } = mountView(view)
    await layout.layOut()
    expect(renderedKeys(container)).toHaveLength(5)

    seed([199])
    await layout.layOut()
    // 880 px: the package row and at least the fifteen rows after it, whatever a row measures.
    expect(renderedKeys(container)[0]).toBe('package:pkg-0')
    expect(renderedKeys(container)).toContain(`${kind}:row-0-14`)
    expect(renderedKeys(container).length).toBeLessThan(60)
  })

  it('empties the selection bar\'s pulldowns when other rows are ticked', async () => {
    seed([1, 1])
    const { container, getByLabelText } = mountView(view)
    await settle()
    const priority = () => getByLabelText(downloads.bulk.priority_aria) as HTMLSelectElement

    await tick(container, `${kind}:row-0-0`)
    await fireEvent.update(priority(), 'high')
    await settle()
    expect(priority().value).toBe('high')

    // One row more, which did not get the priority.
    await tick(container, `${kind}:row-1-0`)
    expect(priority().value).toBe('')
  })

  it('keeps them when the list is read again with the same rows ticked', async () => {
    seed([1, 1])
    const { container, getByLabelText } = mountView(view)
    await settle()
    const priority = () => getByLabelText(downloads.bulk.priority_aria) as HTMLSelectElement
    await tick(container, `${kind}:row-0-0`)
    await fireEvent.update(priority(), 'high')
    await settle()

    seed([1, 1, 1])
    await settle()
    expect(renderedKeys(container)).toContain('package:pkg-2')
    expect(priority().value).toBe('high')
  })

  /** Through Nuxt UI's own select, not the stub. */
  it('applies the same value again to every ticked row after one was added', async () => {
    // Reka measures its popper and scrolls to the option; jsdom has neither.
    vi.stubGlobal('ResizeObserver', class { observe(): void {} unobserve(): void {} disconnect(): void {} })
    Element.prototype.scrollIntoView ??= () => {}
    Element.prototype.hasPointerCapture ??= () => false
    const store = kind === 'link' ? useCollectorStore() : useTransfersStore()
    const update = vi.spyOn(store as ReturnType<typeof useCollectorStore>, 'updatePackages').mockResolvedValue(undefined as never)
    seed([1, 1])
    const { container, getByTestId } = mountView(view, { USelect: Select })
    await settle()
    const pickHigh = async () => {
      const field = within(getByTestId('bulk-action-bar')).getByRole('combobox', { name: downloads.bulk.priority_aria })
      await fireEvent.keyDown(field, { key: 'Enter' })
      const option = await waitFor(() => within(document.body).getByRole('option', { name: /high/i }))
      await fireEvent.keyDown(option, { key: 'Enter' })
      await settle()
    }

    await tick(container, `${kind}:row-0-0`)
    await pickHigh()
    await tick(container, `${kind}:row-1-0`)
    await pickHigh()
    expect(update.mock.calls.map(([ids, change]) => [ids, change])).toEqual([
      [['pkg-0'], { priority: 'high' }],
      [['pkg-0', 'pkg-1'], { priority: 'high' }]
    ])
  })
})
