/**
 * "Active first" in the download list (RD-1730-06): off by default, the running packages on top
 * once it is on, and a move that still acts on the queue's real order.
 */
import { fireEvent } from '@testing-library/vue'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock, toastMock } from '@/test/mocks'
import { nextTick } from 'vue'

import type { Download, DownloadPackage } from '@/api/types'
import downloads from '@/locales/en/downloads.json'
import torrent from '@/locales/en/torrent.json'
import { useTransfersStore } from '@/stores/transfers'
import { listViewStubs, mountComponent } from '@/test/mount'

import DownloadsView from './DownloadsView.vue'

vi.mock('@/api/client', () => apiClientMock({
  GET: vi.fn(async () => ({ data: [] })),
  responseError: vi.fn(),
  errorMessage: vi.fn(),
  resultMessage: vi.fn()
}))
vi.mock('@nuxt/ui/composables', () => toastMock())
vi.mock('vue-router', async importOriginal => ({
  ...await importOriginal<typeof import('vue-router')>(),
  useRoute: () => ({ path: '/downloads', hash: '', query: {} }),
  useRouter: () => ({ replace: vi.fn(async () => undefined), push: vi.fn() })
}))
vi.mock('@/composables/useEventStream', () => eventStreamMock())

const quiet = Object.fromEntries([
  'DirectAddModal', 'PowerCountdownAlert', 'StorageCapacityAlert', 'TorrentKillSwitchAlert', 'CollisionPromptsAlert',
  'PostprocessQueue', 'QueueSummary', 'QueuePauseControl', 'QueueResetFailedMenu'
].map(name => [name, true]))

/** Three packages in queue order; only the second one is loading. */
function mountQueue() {
  const view = mountComponent(DownloadsView, { messages: { downloads, torrent }, stubs: { ...listViewStubs, ...quiet }, keepPinia: true })
  return { ...view, container: view.container as HTMLElement }
}

const shown = (container: HTMLElement) =>
  [...container.querySelectorAll('[data-row-key^="package:"]')].map(row => row.getAttribute('data-row-key')!.slice('package:'.length))
const row = (container: HTMLElement, id: string) => container.querySelector(`[data-row-key="package:${id}"]`) as HTMLElement
const word = (container: HTMLElement, id: string) => row(container, id).querySelector('[data-testid="package-queue-state"]')?.textContent?.trim()

describe('Active first', () => {
  beforeEach(() => {
    localStorage.clear()
    setActivePinia(createPinia())
    const store = useTransfersStore()
    store.packages = ['one', 'two', 'three'].map(id => ({ id, name: id, destination: '/d', priority: 'normal', kind: 'http', created_at: '2026-12-28T10:00:00Z' }) as unknown as DownloadPackage)
    store.downloads = [['one', 'queued'], ['two', 'downloading'], ['three', 'queued']].map(([id, state]) => ({
      id: `file-${id}`, package_id: id, file_name: `${id}.bin`, url: 'https://files.example.com/a', state, kind: 'http',
      committed_bytes: '0', total_bytes: '10', created_at: '2026-12-28T10:00:00Z', position: 0
    }) as unknown as Download)
  })

  it('is off by default, and every package says what it is in words', () => {
    const { container } = mountQueue()
    expect(shown(container)).toEqual(['one', 'two', 'three'])
    expect(['one', 'two', 'three'].map(id => word(container, id))).toEqual(['Waiting · place 1', 'Downloading', 'Waiting · place 2'])
  })

  it('lifts what is loading, keeps the places, and is remembered', async () => {
    const { container, getByTestId } = mountQueue()
    const control = getByTestId('downloads-active-first')
    await fireEvent.click(control.matches('input,button') ? control : control.querySelector('input,button')!)
    await nextTick()
    expect(shown(container)).toEqual(['two', 'one', 'three'])
    expect(word(container, 'one')).toBe('Waiting · place 1')
    expect(localStorage.getItem('rdownloader-active-first-downloads')).toBe('true')
  })

  it('moves by keyboard and by drag in the real order, not in the shown one', async () => {
    localStorage.setItem('rdownloader-active-first-downloads', 'true')
    const { container } = mountQueue()
    const store = useTransfersStore()
    const written: string[][] = []
    store.reorderPackages = vi.fn(async (order: string[]) => { written.push(order) }) as never
    expect(shown(container)).toEqual(['two', 'one', 'three'])

    const handle = (id: string) => row(container, id).querySelector('[data-row-handle]') as HTMLElement
    // Shown right below "one", but "two" is what stands before it in the queue.
    await fireEvent.keyDown(handle('three'), { key: 'ArrowUp' })
    await fireEvent.dragStart(handle('three'))
    await fireEvent.drop(row(container, 'one').querySelector('section')!)
    expect(written).toEqual([['one', 'three', 'two'], ['three', 'one', 'two']])
  })
})
