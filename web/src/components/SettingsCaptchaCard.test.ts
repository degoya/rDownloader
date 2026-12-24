import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'
import { defineComponent, ref } from 'vue'

import { api } from '@/api/client'
import en from '@/locales/en/captcha.json'
import common from '@/locales/en/common.json'
import { describedField, mountComponent } from '@/test/mount'

import SettingsCaptchaCard from './SettingsCaptchaCard.vue'

vi.mock('@/api/client', () => apiClientMock({ responseError: vi.fn(() => 'The solver rejected the key') }))

/**
 * The key field with its trailing slot, where the test button sits, and the notice as an
 * `alert`, where the test's answer is read.
 */
const stubs = {
  UInput: {
    props: ['modelValue'],
    emits: ['update:modelValue'],
    template:
      '<input v-bind="$attrs" :value="modelValue" @input="$emit(\'update:modelValue\', $event.target.value)" /><slot name="trailing" />'
  },
  UAlert: { props: ['title'], template: '<div role="alert">{{ title }}</div>' }
}

const storedConfig = {
  solver: 'two_captcha_compatible',
  endpoint: 'https://api.2captcha.com',
  has_api_key: true,
  manual_enabled: true,
  manual_timeout_seconds: 180,
  allow_plain_http: false
}

const Harness = defineComponent({
  components: { SettingsCaptchaCard },
  setup() {
    const card = ref<{ save: () => Promise<boolean> } | null>(null)
    const save = (): Promise<boolean> | undefined => card.value?.save()
    return { card, save }
  },
  template: '<SettingsCaptchaCard ref="card" /><button @click="save">Save configuration</button>'
})

function renderCard() {
  return mountComponent(Harness, { messages: { captcha: en }, stubs })
}

/** The timeout is the only number field on the card. */
function timeoutField(): HTMLInputElement {
  return screen.getByRole('spinbutton') as HTMLInputElement
}

async function loaded() {
  renderCard()
  await waitFor(() => expect(api.GET).toHaveBeenCalledWith('/api/v1/captcha-config'))
  await waitFor(() => expect(timeoutField().value).toBe('180'))
}

describe('SettingsCaptchaCard', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(api.GET).mockResolvedValue({ data: { ...storedConfig } } as never)
    vi.mocked(api.PUT).mockResolvedValue({ data: { ...storedConfig } } as never)
  })

  /** The API clamps the timeout to this range, so the field must not invite other values. */
  it('offers only the answer timeouts the API actually accepts', async () => {
    await loaded()

    expect(timeoutField().getAttribute('min')).toBe('15')
    expect(timeoutField().getAttribute('max')).toBe('600')
  })

  it('sends only the fields the user actually filled in', async () => {
    await loaded()

    await fireEvent.click(screen.getByRole('button', { name: 'Save configuration' }))

    await waitFor(() => expect(api.PUT).toHaveBeenCalled())
    const [, options] = vi.mocked(api.PUT).mock.calls[0] as unknown as [
      string,
      { body: Record<string, unknown> }
    ]
    expect(options.body).not.toHaveProperty('api_key')
    expect(options.body).not.toHaveProperty('clear_api_key')
    expect(options.body.manual_timeout_seconds).toBe(180)
  })

  /** RD-1420-01: the switch for a plain-http endpoint travels with the save and with the test. */
  it('sends the plain-http switch as it stands with the save and the test', async () => {
    vi.mocked(api.GET).mockResolvedValue({
      data: { ...storedConfig, endpoint: 'http://solver.lan:8000', allow_plain_http: true }
    } as never)
    vi.mocked(api.POST).mockResolvedValue({ data: { balance: 1 } } as never)
    await loaded()

    await fireEvent.click(screen.getByRole('button', { name: en.settings.test.button }))
    await fireEvent.click(screen.getByRole('button', { name: 'Save configuration' }))

    await waitFor(() => expect(api.PUT).toHaveBeenCalled())
    const [, saved] = vi.mocked(api.PUT).mock.calls[0] as unknown as [
      string,
      { body: Record<string, unknown> }
    ]
    expect(saved.body).toMatchObject({ endpoint: 'http://solver.lan:8000', allow_plain_http: true })
    expect(api.POST).toHaveBeenCalledWith('/api/v1/captcha-config/test', {
      body: { allow_plain_http: true, endpoint: 'http://solver.lan:8000' }
    })
  })

  it('never keeps the typed key in the form after saving it', async () => {
    await loaded()
    const key = screen.getByPlaceholderText('••••••••') as HTMLInputElement
    await fireEvent.update(key, 'brand-new-key')

    await fireEvent.click(screen.getByRole('button', { name: 'Save configuration' }))

    await waitFor(() => expect(api.PUT).toHaveBeenCalled())
    const [, options] = vi.mocked(api.PUT).mock.calls[0] as unknown as [
      string,
      { body: Record<string, unknown> }
    ]
    expect(options.body.api_key).toBe('brand-new-key')
    await waitFor(() => expect(key.value).toBe(''))
  })

  it('tests the key that is on screen, so a wrong one need never be saved', async () => {
    await loaded()
    vi.mocked(api.POST).mockResolvedValue({ data: { balance: 12.5 } } as never)
    await fireEvent.update(screen.getByPlaceholderText('••••••••'), 'unsaved-key')

    await fireEvent.click(screen.getByRole('button', { name: en.settings.test.button }))

    await waitFor(() =>
      expect(api.POST).toHaveBeenCalledWith('/api/v1/captcha-config/test', {
        body: { allow_plain_http: false, endpoint: 'https://api.2captcha.com', api_key: 'unsaved-key' }
      })
    )
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('12.5'))
  })

  it('explains a refused key instead of leaving the user guessing', async () => {
    await loaded()
    vi.mocked(api.POST).mockResolvedValue({ error: { code: 'captcha.solver_failed' } } as never)

    await fireEvent.click(screen.getByRole('button', { name: en.settings.test.button }))

    await waitFor(() =>
      expect(screen.getByRole('alert').textContent).toContain('The solver rejected the key')
    )
  })

  it('cannot test a solver that has no key at all', async () => {
    vi.mocked(api.GET).mockResolvedValue({
      data: { ...storedConfig, solver: 'none', has_api_key: false }
    } as never)
    await renderCard()
    await waitFor(() => expect(api.GET).toHaveBeenCalled())

    await waitFor(() =>
      expect(
        (screen.getByRole('button', { name: en.settings.test.button }) as HTMLButtonElement).disabled
      ).toBe(true)
    )
  })
})

/** RD-1650-08: the stored key belongs to its solver, for the save and the test alike. */
describe('SettingsCaptchaCard moved endpoint', () => {
  it('asks for the key again and tests another solver only with a typed one', async () => {
    vi.mocked(api.GET).mockResolvedValue({ data: { ...storedConfig } } as never)
    mountComponent(Harness, { messages: { captcha: en }, stubs: { ...stubs, UFormField: describedField } })
    await waitFor(() => expect(timeoutField().value).toBe('180'))
    const endpoint = screen.getByPlaceholderText('https://api.2captcha.com')
    const testButton = () => screen.getByRole('button', { name: en.settings.test.button }) as HTMLButtonElement

    await fireEvent.update(endpoint, 'https://API.2captcha.com:443')
    expect(screen.queryByText(common.forms.credential_address_changed)).toBeNull()
    expect(testButton().disabled).toBe(false)

    await fireEvent.update(endpoint, 'https://solver.example')
    expect(screen.getByText(common.forms.credential_address_changed)).toBeTruthy()
    expect(testButton().disabled).toBe(true)
    await fireEvent.update(screen.getByPlaceholderText('••••••••'), 'typed-key')
    expect(testButton().disabled).toBe(false)
  })
})
