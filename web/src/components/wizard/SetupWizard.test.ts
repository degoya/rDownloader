/**
 * The setup wizard offers "Back" only where there is a step to go back to (RD-120-48).
 *
 * The screenshot run caught it on the password step, drawn disabled but drawn: a way back out of
 * the first step reads as an offer the wizard cannot keep.
 */
import { fireEvent, render, screen, waitFor } from '@testing-library/vue'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import wizard from '@/locales/en/wizard.json'
import { useSessionStore } from '@/stores/session'
import { createTestI18n, uiStubs } from '@/test/mount'

const get = vi.hoisted(() => vi.fn(async (): Promise<{ data: unknown }> => ({ data: undefined })))
vi.mock('@/api/client', () => apiClientMock({
  GET: get,
  POST: vi.fn(async () => ({ data: undefined })),
  responseError: vi.fn(() => '')
}))

// The steps are someone else's subject, and some of them reach Nuxt UI's `#imports`.
const empty = { default: { template: '<div />' } }
vi.mock('@/components/AppSignature.vue', () => empty)
vi.mock('@/components/settings/SettingsMcpAccess.vue', () => empty)
vi.mock('@/components/wizard/WizardPairingStep.vue', () => empty)
vi.mock('@/components/wizard/WizardPasswordStep.vue', () => empty)
// Exposes what the wizard calls on "Continue", as the real step does.
vi.mock('@/components/wizard/WizardSelectionStep.vue', () => ({
  default: { template: '<div />', setup: (_: unknown, { expose }: { expose: (value: object) => void }) => expose({ apply: async () => true }) }
}))
vi.mock('@/components/wizard/WizardRestore.vue', () => ({
  default: { emits: ['done', 'back'], template: '<div data-testid="restore"><button @click="$emit(\'done\')">restored</button></div>' }
}))
vi.mock('@/components/wizard/WizardServicesStep.vue', () => empty)
vi.mock('@/components/wizard/WizardStorageStep.vue', () => empty)

const { default: SetupWizard } = await import('./SetupWizard.vue')

const stubs = {
  ...uiStubs,
  UStepper: true
}

describe('SetupWizard', () => {
  it('shows no Back on the first step and one on the next', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    // A re-run starts on the password step with the password already set, so it can advance.
    useSessionStore().wizardRerun = true
    render(SetupWizard, { global: { plugins: [pinia, createTestI18n({ wizard })] as never[], stubs: stubs as never } })

    expect(screen.queryByRole('button', { name: wizard.actions.back })).toBeNull()
    await fireEvent.click(screen.getByRole('button', { name: wizard.actions.continue }))
    expect(screen.getByRole('button', { name: wizard.actions.back })).toBeTruthy()
  })

  it('pairs the client right after the password, long before the services step (RD-150-17)', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    useSessionStore().wizardRerun = true
    render(SetupWizard, { global: { plugins: [pinia, createTestI18n({ wizard })] as never[], stubs: stubs as never } })

    await fireEvent.click(screen.getByRole('button', { name: wizard.actions.continue }))

    // The accounts that need the extension come in the last step; the extension is paired here.
    expect(screen.getByText(wizard.steps.pairing.lead)).toBeTruthy()
    expect(screen.queryByText(wizard.steps.services.lead)).toBeNull()
  })

  function untouched(answer: Record<string, unknown> = {}) {
    const pinia = createPinia()
    setActivePinia(pinia)
    const session = useSessionStore()
    session.setupRequired = true
    session.restoreOffered = true
    session.wizardActive = true
    get.mockResolvedValue({ data: { setup_required: true, restore_offered: false, setup_restoring: false, authenticated: false, ...answer } })
    render(SetupWizard, { global: { plugins: [pinia, createTestI18n({ wizard })] as never[], stubs: stubs as never } })
    return session
  }

  it('asks an untouched installation for the way first, and lets one go back to it (RD-1720-06)', async () => {
    untouched()
    expect(screen.queryByText(wizard.steps.password.lead)).toBeNull()
    await fireEvent.click(screen.getByTestId('wizard-start-fresh'))
    expect(screen.getByText(wizard.steps.password.lead)).toBeTruthy()
    await fireEvent.click(screen.getByRole('button', { name: wizard.actions.back }))
    expect(screen.getByTestId('wizard-start-restore')).toBeTruthy()
  })

  it('hands over to the sign-in after a restore', async () => {
    const session = untouched({ setup_required: false })
    await fireEvent.click(screen.getByTestId('wizard-start-restore'))
    await fireEvent.click(screen.getByText('restored'))
    await waitFor(() => expect(session.wizardActive).toBe(false))
  })

  it('asks for a password when the restored backup had none', async () => {
    const session = untouched()
    await fireEvent.click(screen.getByTestId('wizard-start-restore'))
    await fireEvent.click(screen.getByText('restored'))
    await waitFor(() => expect(screen.getByText(wizard.steps.password.lead)).toBeTruthy())
    expect(session.wizardActive).toBe(true)
  })

  it('waits when another browser is restoring', () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    useSessionStore().setupRestoring = true
    render(SetupWizard, { global: { plugins: [pinia, createTestI18n({ wizard })] as never[], stubs: stubs as never } })
    expect(screen.getByTestId('restore')).toBeTruthy()
  })
})
