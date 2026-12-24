/**
 * RD-1650-24: two questions of the Downloads view say what the settings behind them do: clearing
 * the failed packages (`clear_failed_delete_files`) and resetting a finished file (its package's
 * collision rule).
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, confirmMock, eventStreamMock, toastMock } from '@/test/mocks'
import { defineComponent, h, ref } from 'vue'

import type { Download } from '@/api/types'
import downloads from '@/locales/en/downloads.json'
import { useTransfersStore } from '@/stores/transfers'
import { mountComponent } from '@/test/mount'

import type { useQueueSelection } from './useQueueSelection'

const get = vi.fn()
const confirm = vi.hoisted(() => vi.fn(async (_options: { description: string }) => false))
const open = vi.hoisted(() => vi.fn(() => ({ result: Promise.resolve(undefined) })))
vi.mock('@/api/client', () => apiClientMock({ GET: (...args: unknown[]) => get(...args) }))
vi.mock('@/composables/useEventStream', () => eventStreamMock())
vi.mock('@/composables/useConfirm', () => confirmMock(confirm))
vi.mock('@nuxt/ui/composables', () => toastMock({ overlay: { open } }))
const getPolicy = vi.hoisted(() => vi.fn())
vi.mock('@/api/storage', async original => ({
  ...await original<typeof import('@/api/storage')>(),
  getPackageCollisionPolicy: getPolicy
}))

const { useDownloadsActions } = await import('./useDownloadsActions')

function mountActions(files: Partial<Download>[] = []): ReturnType<typeof useDownloadsActions> {
  let actions: ReturnType<typeof useDownloadsActions> | null = null
  const selection = { selectedIds: ref([]), clear: vi.fn() } as unknown as ReturnType<typeof useQueueSelection>
  mountComponent(defineComponent({
    setup() {
      actions = useDownloadsActions({ selection, groups: ref([]), packageDownloads: () => [] })
      return () => h('div')
    }
  }), { messages: { downloads } })
  useTransfersStore().downloads = files as Download[]
  return actions!
}

describe('clearing the failed packages', () => {
  beforeEach(() => confirm.mockClear())

  it.each([
    ['all files go while the setting is on', { data: { clear_failed_delete_files: true } }, downloads.confirm.clear_failed],
    ['finished files stay while it is off', { data: { clear_failed_delete_files: false } }, downloads.confirm.clear_failed_keep],
    ['the loss is named when the setting cannot be read', { error: {} }, downloads.confirm.clear_failed]
  ])('%s', async (_name, answer, text) => {
    get.mockResolvedValue(answer)
    await mountActions().clearDownloads('failed')
    expect(confirm.mock.calls[0]?.[0].description).toBe(text)
  })
})

describe('resetting finished files', () => {
  const file = (id: string, package_id: string, state = 'completed') => ({ id, package_id, state, file_name: `${id}.bin` }) as Partial<Download>

  beforeEach(() => {
    open.mockClear()
    getPolicy.mockReset()
    getPolicy.mockResolvedValue({ ok: true, data: { effective: { policy: 'overwrite' } } })
  })

  it('hands the dialog the collision rule of their package', async () => {
    await mountActions([file('a', 'p1'), file('b', 'p2', 'failed')]).resetDownloads(['a', 'b'])
    expect(getPolicy).toHaveBeenCalledWith('p1')
    expect(open).toHaveBeenCalledWith({ files: ['a.bin', 'b.bin'], hasCompleted: true, policy: 'overwrite' })
  })

  it('hands it none for several packages or an unread rule, and asks nothing without a finished file', async () => {
    await mountActions([file('a', 'p1'), file('b', 'p2')]).resetDownloads(['a', 'b'])
    expect(open).toHaveBeenLastCalledWith(expect.objectContaining({ policy: null }))
    await mountActions([file('a', 'p1', 'failed')]).resetDownloads(['a'])
    expect(open).toHaveBeenLastCalledWith(expect.objectContaining({ hasCompleted: false, policy: null }))
    expect(getPolicy).not.toHaveBeenCalled()
    getPolicy.mockResolvedValue({ ok: false, message: null })
    await mountActions([file('a', 'p1')]).resetDownloads(['a'])
    expect(open).toHaveBeenLastCalledWith(expect.objectContaining({ hasCompleted: true, policy: null }))
  })
})
