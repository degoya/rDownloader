/** RD-1650-24: the countdown says how many paused files the action does not wait for. */
import { screen } from '@testing-library/vue'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock } from '@/test/mocks'

import type { Download } from '@/api/types'
import power from '@/locales/en/power.json'
import { useTransfersStore } from '@/stores/transfers'
import { mountComponent } from '@/test/mount'

const pending = { action: 'shutdown', runs_at: '2020-01-01T00:00:00Z' }
vi.mock('@/api/client', () => apiClientMock({ GET: vi.fn(async () => ({ data: { pending, paused_reason: null } })) }))
vi.mock('@/composables/useEventStream', () => eventStreamMock())

const { default: PowerCountdownAlert } = await import('./PowerCountdownAlert.vue')
const UAlert = { props: ['title', 'description'], template: '<div role="alert"><b>{{ title }}</b><p data-testid="text">{{ description }}</p></div>' }

async function countdown(states: string[]): Promise<string | null> {
  setActivePinia(createPinia())
  useTransfersStore().downloads = states.map((state, index) => ({ id: `d${index}`, state })) as unknown as Download[]
  mountComponent(PowerCountdownAlert, { messages: { power }, stubs: { UAlert }, keepPinia: true })
  return (await screen.findByTestId('text')).textContent
}

describe('PowerCountdownAlert', () => {
  it('names the paused files and leaves the rest out', async () => {
    expect(await countdown(['paused', 'completed', 'paused'])).toBe('In 0 s — cancel to keep the machine on. 2 paused files stay unfinished.')
  })

  it('says nothing about them when none is paused', async () => {
    expect(await countdown(['completed'])).toBe('In 0 s — cancel to keep the machine on.')
  })
})
