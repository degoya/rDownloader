import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import { apiClientMock, eventStreamMock } from '@/test/mocks'

import { i18n, setLocale } from '@/i18n'

const { add, post } = vi.hoisted(() => ({ add: vi.fn(), post: vi.fn() }))
vi.mock('@nuxt/ui/composables', () => ({ useToast: () => ({ add }) }))
vi.mock('vue-router', () => ({ useRoute: () => ({ query: {}, path: '/' }), useRouter: () => ({ replace: vi.fn() }) }))
vi.mock('@/composables/useIntakeModal', () => ({ useIntakeModal: () => async () => ({ text: 'https://cloud.example.org/s/abc' }) }))
const handlers: Record<string, (event: MessageEvent) => void> = {}
vi.mock('@/composables/useEventStream', () => eventStreamMock({
  subscribeEvents: (registered: Record<string, (event: MessageEvent) => void>) => {
    Object.assign(handlers, registered)
    return () => {}
  }
}))
vi.mock('@/api/client', () => apiClientMock({ GET: vi.fn(async () => ({ data: [] })), POST: post, responseError: vi.fn(() => '') }))

const { useGrabberIntake } = await import('./useGrabberIntake')
const { useCollectorStore } = await import('@/stores/collector')

/** Pastes one folder whose answer left `leftOut` links out, and returns the toasts' titles. */
async function paste(leftOut: number): Promise<string[]> {
  post.mockResolvedValue({
    data: {
      batch: { id: 'b' }, packages: [], candidates: [],
      skipped_excluded: 0, skipped_disabled: 0, crawled_found: 1000, crawled_dropped: 0, crawled_left_out: leftOut
    }
  })
  let addLinks: () => Promise<void> = async () => {}
  mount(defineComponent({ setup() { addLinks = useGrabberIntake().addLinks; return () => h('div') } }), { global: { plugins: [i18n] } })
  await addLinks()
  return add.mock.calls.map(([toast]) => (toast as { title: string }).title)
}

describe('links of a pasted folder', () => {
  beforeEach(async () => {
    setActivePinia(createPinia())
    await setLocale('en')
    add.mockReset()
  })

  it('says how many links a cut folder is missing (RD-1650-21)', async () => {
    expect(await paste(234)).toEqual(['234 links are missing: at most 1000 are taken from one address or document'])
  })

  it('says nothing about a folder that arrived whole', async () => {
    expect(await paste(0)).toEqual([])
  })

  it('shows what a capture left out once, also when the LinkGrabber opens later', async () => {
    useCollectorStore().connectEvents()
    handlers['collector.changed']?.(new MessageEvent('collector.changed', { data: JSON.stringify({ payload: { links_left_out: 3 } }) }))
    const open = () => mount(defineComponent({ setup() { useGrabberIntake(); return () => h('div') } }), { global: { plugins: [i18n] } })
    open().unmount()
    open()
    expect(add).toHaveBeenCalledTimes(1)
    expect(add.mock.calls[0]?.[0].title).toBe('3 links are missing: at most 1000 are taken from one address or document')
  })
})
