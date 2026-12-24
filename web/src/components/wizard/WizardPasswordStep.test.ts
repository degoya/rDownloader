/**
 * The first setup asks for the time zone beside the password (RD-1650-19): the browser's is chosen
 * already, the person can change it, and what the field shows is what is sent.
 */
import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import auth from '@/locales/en/auth.json'
import wizard from '@/locales/en/wizard.json'
import { defaultSettings } from '@/settingsDefaults'
import { useSessionStore } from '@/stores/session'
import { mountComponent } from '@/test/mount'

const post = vi.hoisted(() => vi.fn())
vi.mock('@/api/client', () => apiClientMock({
  GET: vi.fn(async () => ({ data: { wizard_completed: false } })),
  POST: post,
  responseError: vi.fn(() => '')
}))

const { default: WizardPasswordStep } = await import('./WizardPasswordStep.vue')
const PASSWORD = 'correct-horse-battery'

function browserIn(timeZone: string | undefined): void {
  vi.spyOn(Intl, 'DateTimeFormat').mockReturnValue(
    { resolvedOptions: () => ({ timeZone }) } as unknown as Intl.DateTimeFormat
  )
}

function mount(setupRequired: boolean) {
  const view = mountComponent(WizardPasswordStep, { messages: { auth, wizard } })
  useSessionStore().setupRequired = setupRequired
  return view
}

const zone = () => screen.getByTestId('wizard-timezone') as HTMLInputElement

async function submit(): Promise<void> {
  for (const id of ['wizard-password', 'wizard-password-confirm']) {
    await fireEvent.update(screen.getByTestId(id), PASSWORD)
  }
  await fireEvent.click(screen.getByRole('button', { name: wizard.password.submit }))
  await waitFor(() => expect(post).toHaveBeenCalled())
}

beforeEach(() => {
  post.mockReset()
  post.mockResolvedValue({ data: {} })
})
afterEach(() => { vi.restoreAllMocks() })

describe('WizardPasswordStep', () => {
  it('starts with the time zone of the browser and sends it with the first password', async () => {
    browserIn('America/New_York')
    mount(true)
    await waitFor(() => expect(zone().value).toBe('America/New_York'))
    await submit()
    expect(post).toHaveBeenNthCalledWith(1, '/api/v1/auth/setup', {
      body: { password: PASSWORD, timezone: 'America/New_York' }
    })
  })

  it('sends the zone the person chose instead', async () => {
    browserIn('America/New_York')
    mount(true)
    await waitFor(() => expect(zone()).toBeTruthy())
    await fireEvent.update(zone(), 'Europe/Lisbon')
    await submit()
    expect(post).toHaveBeenNthCalledWith(1, '/api/v1/auth/setup', {
      body: { password: PASSWORD, timezone: 'Europe/Lisbon' }
    })
  })

  it('shows the zone the service has when the browser names none', async () => {
    browserIn(undefined)
    mount(true)
    await waitFor(() => expect(zone().value).toBe(defaultSettings().bandwidth_timezone))
  })

  it('offers no zone once the installation is set up', async () => {
    browserIn('America/New_York')
    mount(false)
    await waitFor(() => expect(screen.getByText(wizard.password.configured)).toBeTruthy())
    expect(screen.queryByTestId('wizard-timezone')).toBeNull()
  })
})
