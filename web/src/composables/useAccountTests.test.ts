/**
 * The account check's result in the accounts tab (RD-1600-05): the traffic a provider reports,
 * what is left and, where it says so, what is used, in the row's badge and in the notice.
 */
import { flushPromises } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'
import { defineComponent, h, ref } from 'vue'

import { api } from '@/api/client'
import type { Account, AccountTest } from '@/api/types'
import common from '@/locales/en/common.json'
import network from '@/locales/en/network.json'
import { mountComponent } from '@/test/mount'
import { formatBytes } from '@/utils/format'

import { useAccountTests } from './useAccountTests'

vi.mock('@/api/client', () => apiClientMock({ responseError: vi.fn(() => 'refused') }))

const ACCOUNT = { id: 'a1', label: 'Main', enabled: true } as unknown as Account
const GIB = 1024 ** 3

function mountTests() {
  let composable: ReturnType<typeof useAccountTests> | null = null
  const message = ref<string | null>(null)
  const Harness = defineComponent({
    setup() {
      composable = useAccountTests(ref(null), message)
      return () => h('div')
    }
  })
  mountComponent(Harness, { messages: { common, network } })
  return { tests: composable! as ReturnType<typeof useAccountTests>, message }
}

function answer(result: Partial<AccountTest>): void {
  vi.mocked(api.POST).mockResolvedValue({
    data: { valid: true, premium: true, label: [], traffic_left: null, traffic_used: null, ...result }
  } as never)
}

beforeEach(() => {
  vi.mocked(api.POST).mockReset()
})

describe('useAccountTests', () => {
  it('shows the used traffic beside what is left, in the badge and the notice', async () => {
    answer({ traffic_left: String(40 * GIB), traffic_used: String(10 * GIB) })
    const { tests, message } = mountTests()
    await tests.testAccount(ACCOUNT)
    await flushPromises()
    const left = `${formatBytes(String(40 * GIB))} available`
    const used = `${formatBytes(String(10 * GIB))} used`
    expect(tests.testBadge('a1')).toBe(`${left} · ${used}`)
    expect(message.value).toContain(`${left} · ${used}`)
  })

  it('shows only what is left when the provider does not report the use', async () => {
    answer({ traffic_left: String(40 * GIB) })
    const { tests } = mountTests()
    await tests.testAccount(ACCOUNT)
    await flushPromises()
    expect(tests.testBadge('a1')).toBe(`${formatBytes(String(40 * GIB))} available`)
  })

  it('shows the used traffic alone when that is all the provider reports', async () => {
    answer({ traffic_used: String(10 * GIB) })
    const { tests } = mountTests()
    await tests.testAccount(ACCOUNT)
    await flushPromises()
    expect(tests.testBadge('a1')).toBe(`${formatBytes(String(10 * GIB))} used`)
  })
})
