/** The notice that a restored backup left the second factor behind (RD-1720-06). */
import { fireEvent, screen } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import auth from '@/locales/en/auth.json'
import { mountComponent, settle } from '@/test/mount'

const get = vi.hoisted(() => vi.fn())
vi.mock('@/api/client', () => apiClientMock({ GET: get }))

const { default: SecondFactorNotice } = await import('./SecondFactorNotice.vue')

// The close button is the alert's own.
const stubs = {
  UAlert: {
    props: ['title', 'actions'],
    emits: ['update:open'],
    template: '<div v-bind="$attrs">{{ title }}<a v-for="a in actions" :key="a.to" :href="a.to">{{ a.label }}</a>'
      + '<button @click="$emit(\'update:open\', false)">close</button></div>'
  }
}

async function mount(lost: boolean) {
  get.mockResolvedValue({ data: { second_factor_lost: lost } })
  const view = mountComponent(SecondFactorNotice, { messages: { auth }, stubs })
  await settle()
  return view
}

beforeEach(() => localStorage.clear())

describe('SecondFactorNotice', () => {
  it('leads to the security page while the factor is missing, and says nothing otherwise', async () => {
    const view = await mount(true)
    expect(screen.getByRole('link').getAttribute('href')).toBe('/settings/security?tab=signin')
    view.unmount()
    await mount(false)
    expect(screen.queryByTestId('second-factor-notice')).toBeNull()
  })

  it('stays closed once closed, and comes back for another restore', async () => {
    let view = await mount(true)
    await fireEvent.click(screen.getByRole('button'))
    expect(screen.queryByTestId('second-factor-notice')).toBeNull()
    view.unmount()
    view = await mount(true)
    expect(screen.queryByTestId('second-factor-notice')).toBeNull()
    view.unmount()
    view = await mount(false)
    view.unmount()
    await mount(true)
    expect(screen.getByTestId('second-factor-notice')).toBeTruthy()
  })
})
