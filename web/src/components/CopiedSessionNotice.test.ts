/** The notice after a sign-in was ended because its cookie was used in two places (RD-1750-05). */
import { fireEvent, screen } from '@testing-library/vue'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import auth from '@/locales/en/auth.json'
import { useSessionStore } from '@/stores/session'
import { mountComponent, settle } from '@/test/mount'

const remove = vi.hoisted(() => vi.fn())
vi.mock('@/api/client', () => apiClientMock({ DELETE: remove }))

const { default: CopiedSessionNotice } = await import('./CopiedSessionNotice.vue')

const stubs = {
  UAlert: {
    props: ['title', 'actions'],
    emits: ['update:open'],
    template: '<div v-bind="$attrs">{{ title }}<a v-for="a in actions" :key="a.to" :href="a.to">{{ a.label }}</a>'
      + '<button @click="$emit(\'update:open\', false)">close</button></div>'
  }
}

beforeEach(() => setActivePinia(createPinia()))

it('leads to the devices and the tokens, and goes only once the service has forgotten it', async () => {
  const session = useSessionStore()
  mountComponent(CopiedSessionNotice, { messages: { auth }, stubs, keepPinia: true })
  expect(screen.queryByTestId('copied-session-notice')).toBeNull()

  session.copiedSessionAt = '2026-12-29T18:00:00Z'
  await settle()
  expect(screen.getAllByRole('link').map(link => link.getAttribute('href')))
    .toEqual(['/settings/security?tab=sessions', '/settings/clients?tab=api'])

  remove.mockResolvedValueOnce({ error: { code: 'x' } })
  await fireEvent.click(screen.getByRole('button'))
  await settle()
  expect(screen.queryByTestId('copied-session-notice')).not.toBeNull()

  remove.mockResolvedValueOnce({ data: undefined })
  await fireEvent.click(screen.getByRole('button'))
  await settle()
  expect(remove).toHaveBeenCalledWith('/api/v1/sessions/copied')
  expect(screen.queryByTestId('copied-session-notice')).toBeNull()
})
