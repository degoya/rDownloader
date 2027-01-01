/**
 * "Update now" for a container whose update helper is ready (RD-1760-04): the dialog asks for the
 * password in place of showing the command, follows the update through the restart, and asks once
 * more when downloads run. A helper that starts nothing now says why and leaves the command.
 */
import { fireEvent, screen } from '@testing-library/vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { confirmMock, toastMock } from '@/test/mocks'

import type { UpdateHelper, UpdateInstall, UpdateStatus } from '@/api/updates'
import server from '@/locales/en/server.json'
import system from '@/locales/en/system.json'
import { axeViolations } from '@/test/axe'
import { updateOffer, updateStatus } from '@/test/fixtures/updates'
import { mountComponent } from '@/test/mount'

const fetchUpdateStatus = vi.fn()
const requestUpdate = vi.fn()
vi.mock('@/composables/useConfirm', () => confirmMock(vi.fn()))
vi.mock('@nuxt/ui/composables', () => toastMock())
vi.mock('@/api/updates', async (original) => ({
  ...(await original<typeof import('@/api/updates')>()),
  fetchUpdateStatus: () => fetchUpdateStatus(),
  requestUpdate: (password: string, allowActive?: boolean) => requestUpdate(password, allowActive)
}))

const { default: UpdateDetailsModal } = await import('./UpdateDetailsModal.vue')
const { default: UpdateAvailableNotice } = await import('./settings/UpdateAvailableNotice.vue')
const { useUpdateStatus, FOLLOW_INTERVAL_MS } = await import('@/composables/useUpdateStatus')

const modal = {
  props: ['open', 'title'],
  template: '<div v-if="open" data-testid="modal"><h2>{{ title }}</h2><slot name="body" /><slot name="footer" /></div>'
}
const confirmation = {
  props: ['modelValue'],
  template: '<input aria-label="password" :value="modelValue" @input="$emit(\'update:modelValue\', $event.target.value)">'
}
const command = 'docker pull ghcr.io/degoya/rdownloader:latest'
const offer = updateOffer('1.78.0', '2027-01-10T12:00:00Z', { action: 'command', command })

function install(state: UpdateInstall['state'], reason: string | null = null): UpdateInstall {
  return { state, from_version: '1.77.0', target_version: '1.78.0', reason, started_at: '2027-01-10T13:00:00Z', updated_at: '2027-01-10T13:00:05Z' }
}
function helper(state: UpdateHelper['state'], until: string | null = null): UpdateHelper {
  return { state, until, seen_at: '2027-01-10T13:00:00Z' }
}
function status(patch: Partial<UpdateStatus> = {}): UpdateStatus {
  return updateStatus({ current_version: '1.77.0', install_kind: 'docker', available: offer, helper: helper('ready'), ...patch })
}
function mountDialog() {
  return mountComponent(UpdateDetailsModal, {
    props: { open: true, offer, kind: 'docker' },
    messages: { system, server },
    stubs: { UModal: modal, NewAccessConfirmation: confirmation, ULink: { template: '<a v-bind="$attrs"><slot /></a>' } }
  })
}
function mountNotice() {
  return mountComponent(UpdateAvailableNotice, { props: { offer, kind: 'docker' }, messages: { system, server } })
}

describe('updating a container from the interface', () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    fetchUpdateStatus.mockReset()
    requestUpdate.mockReset()
    const shared = useUpdateStatus()
    shared.status.value = status()
    shared.installFailure.value = null
    shared.followed.value = false
    shared.lost.value = false
  })
  afterEach(async () => {
    fetchUpdateStatus.mockResolvedValue({ ok: true, data: status({ install: install('done') }) })
    await vi.advanceTimersByTimeAsync(FOLLOW_INTERVAL_MS)
    vi.useRealTimers()
  })

  it('takes the password and follows the update to the new version', async () => {
    requestUpdate.mockResolvedValue({ ok: true, data: install('preparing') })
    fetchUpdateStatus
      .mockResolvedValueOnce({ ok: true, data: status({ install: install('waiting') }) })
      .mockResolvedValueOnce({ ok: false, status: 0, message: null })
      .mockResolvedValueOnce({ ok: true, data: status({ current_version: '1.78.0', available: null, install: install('done') }) })
    mountDialog()
    expect(screen.queryByTestId('update-command')).toBeNull()
    await fireEvent.update(screen.getByLabelText('password'), 'hunter2')
    await fireEvent.submit(screen.getByTestId('update-request'))
    await vi.waitFor(() => expect(requestUpdate).toHaveBeenCalledWith('hunter2', false))
    await vi.advanceTimersByTimeAsync(FOLLOW_INTERVAL_MS)
    expect(screen.getByTestId('update-install-progress').textContent).toContain(system.updates.install.state.waiting)
    await vi.advanceTimersByTimeAsync(FOLLOW_INTERVAL_MS)
    expect(screen.getByTestId('update-install-reconnecting')).toBeTruthy()
    await vi.advanceTimersByTimeAsync(FOLLOW_INTERVAL_MS)
    expect(screen.getByTestId('update-install-outcome').textContent).toContain('Updated to 1.78.0.')
  })

  it('takes a version newer than the wanted one as done, too', async () => {
    requestUpdate.mockResolvedValue({ ok: true, data: install('preparing') })
    fetchUpdateStatus.mockResolvedValue({ ok: true, data: status({ current_version: '1.79.0', available: null }) })
    mountDialog()
    await fireEvent.submit(screen.getByTestId('update-request'))
    await vi.advanceTimersByTimeAsync(FOLLOW_INTERVAL_MS)
    expect(screen.getByTestId('update-install-outcome').textContent).toContain('Updated to 1.79.0.')
  })

  it('names the running downloads and asks once more, keeping the password', async () => {
    requestUpdate.mockResolvedValueOnce({ ok: false, status: 409, message: { code: 'update.transfers_active', params: { count: '2' } } })
    mountDialog()
    await fireEvent.update(screen.getByLabelText('password'), 'hunter2')
    await fireEvent.submit(screen.getByTestId('update-request'))
    await vi.waitFor(() => expect(screen.getByTestId('update-request-refused').textContent).toContain('2 downloads'))
    expect(screen.getByTestId('update-request-start').textContent).toContain(system.updates.install.anyway)
    requestUpdate.mockResolvedValueOnce({ ok: true, data: install('preparing') })
    await fireEvent.submit(screen.getByTestId('update-request'))
    await vi.waitFor(() => expect(requestUpdate).toHaveBeenLastCalledWith('hunter2', true))
  })

  it('says why it went back', async () => {
    const shared = useUpdateStatus()
    shared.status.value = status({ install: install('rolled_back', 'update.helper_not_healthy') })
    mountDialog()
    const outcome = screen.getByTestId('update-install-outcome').textContent
    expect(outcome).toContain('1.77.0 runs again')
    expect(outcome).toContain(server.codes['update.helper_not_healthy'])
  })

  it.each(['silent', 'outdated', 'setup', 'quiet_time', 'rate_limit', 'sign_in_off'] as const)('leaves the command and says why while the helper is %s', (state) => {
    useUpdateStatus().status.value = status({ helper: helper(state, state === 'quiet_time' ? '2027-01-10T06:00:00Z' : null) })
    mountDialog()
    expect(screen.getByDisplayValue(command)).toBeTruthy()
    const reason = screen.getByTestId('update-helper-reason').textContent
    expect(reason).toContain(server.codes[`update.helper_${state}`])
    expect(reason?.includes('Possible again from')).toBe(state === 'quiet_time')
    expect(screen.queryByTestId('update-request-start')).toBeNull()
  })

  it('hides the command while another update runs, which it would run into', () => {
    useUpdateStatus().status.value = status({ helper: helper('busy') })
    mountDialog()
    expect(screen.queryByTestId('update-command')).toBeNull()
    expect(screen.getByTestId('update-helper-reason').textContent).toContain(server.codes['update.helper_busy'])
  })

  it('hides it while its own update runs, too, without calling that another one', () => {
    useUpdateStatus().status.value = status({ helper: helper('busy'), install: install('installing') })
    mountDialog()
    expect(screen.queryByTestId('update-command')).toBeNull()
    expect(screen.queryByTestId('update-helper-reason')).toBeNull()
    // Nor the advice for an installation somebody replaces by hand.
    expect(screen.queryByTestId('update-download')).toBeNull()
  })

  it('shows the command alone without a helper', () => {
    useUpdateStatus().status.value = status({ helper: null })
    mountDialog()
    expect(screen.getByTestId('update-command')).toBeTruthy()
    expect(screen.queryByTestId('update-helper-reason')).toBeNull()
  })

  it('offers it on the update page as well, where it opens the dialog', async () => {
    const { container, emitted } = mountNotice()
    expect(screen.queryByTestId('update-notice-command')).toBeNull()
    await fireEvent.click(screen.getByTestId('update-notice-request'))
    expect(emitted().details).toHaveLength(1)
    expect(requestUpdate).not.toHaveBeenCalled()
    expect(await axeViolations(container)).toBe('')
  })
})
