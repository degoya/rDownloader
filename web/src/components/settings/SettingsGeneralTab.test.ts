import { fireEvent, screen } from '@testing-library/vue'
import { describe, expect, it } from 'vitest'

import settingsMessages from '@/locales/en/settings.json'
import { defaultSettings } from '@/settingsDefaults'
import { axeViolations } from '@/test/axe'
import { mountComponent, settle, unitOf } from '@/test/mount'

import SettingsGeneralTab from './SettingsGeneralTab.vue'

function mount(extra: Record<string, unknown> = {}) {
  const settings = { ...defaultSettings(), ...extra }
  return mountComponent(SettingsGeneralTab, {
    messages: { settings: settingsMessages },
    props: { modelValue: settings as never }
  })
}

/** RD-191-12: the automatic retry of failed downloads, its interval and rounds under its switch. */
describe('SettingsGeneralTab automatic retry', () => {
  function mountRetry(enabled: boolean) {
    return mount({ auto_retry_failed: enabled, auto_retry_interval_hours: 12, auto_retry_max_rounds: 0 })
  }

  it('offers the switch and keeps its options out of sight while it is off', () => {
    mountRetry(false)

    expect(screen.getByText('Retry failed downloads automatically')).toBeTruthy()
    expect(screen.getByTestId('auto-retry-switch')).toBeTruthy()
    expect(screen.queryByTestId('auto-retry-options')).toBeNull()
  })

  it('shows the interval in hours and the rounds once it is on', () => {
    mountRetry(true)

    const interval = screen.getByTestId('auto-retry-interval') as HTMLInputElement
    expect(interval.value).toBe('12')
    expect(interval.min).toBe('1')
    expect(interval.max).toBe('24')
    const rounds = screen.getByTestId('auto-retry-rounds') as HTMLInputElement
    expect(rounds.value).toBe('0')
    expect(rounds.max).toBe('100')
    expect(screen.getByText('Rounds per download')).toBeTruthy()
  })
})

/** RD-1410-01: package by package, a switch beside the simultaneous downloads, off by default. */
describe('SettingsGeneralTab package by package', () => {
  it('offers the switch off and names its price', () => {
    mount()

    expect(screen.getByTestId('sequential-packages-switch').getAttribute('aria-checked')).toBe('false')
    expect(screen.getByText(settingsMessages.sequential_packages.label)).toBeTruthy()
    expect(settingsMessages.sequential_packages.description).toMatch(/whole list waits/)
  })

  it('switches it on in the settings it edits', async () => {
    const settings: Record<string, unknown> = { ...defaultSettings() }
    mountComponent(SettingsGeneralTab, {
      messages: { settings: settingsMessages },
      props: { modelValue: settings as never }
    })

    await fireEvent.click(screen.getByRole('switch', { name: settingsMessages.sequential_packages.label }))
    await settle()

    expect(settings.sequential_packages).toBe(true)
  })

  it('shows a stored on as on', () => {
    mount({ sequential_packages: true })

    expect(screen.getByTestId('sequential-packages-switch').getAttribute('aria-checked')).toBe('true')
  })
})

/** RD-1710-03: replacing a slow connection is on unless somebody switches it off. */
describe('SettingsGeneralTab slow connections', () => {
  it('is on and can be switched off', async () => {
    const settings: Record<string, unknown> = { ...defaultSettings() }
    mountComponent(SettingsGeneralTab, {
      messages: { settings: settingsMessages },
      props: { modelValue: settings as never }
    })
    const toggle = screen.getByRole('switch', { name: settingsMessages.replace_slow_connections.label })
    expect(toggle.getAttribute('aria-checked')).toBe('true')

    await fireEvent.click(toggle)
    await settle()

    expect(settings.replace_slow_connections).toBe(false)
  })
})

/** RD-1340-01: the retries' middle stage and long wait beside the retry count. */
describe('SettingsGeneralTab retry stages', () => {
  it('shows the middle stage as a count and the long wait in minutes', () => {
    mount({ retry_middle_attempts: 4, retry_long_wait_minutes: 45 })

    const middle = screen.getByTestId('retry-middle-attempts') as HTMLInputElement
    expect(middle.value).toBe('4')
    expect(middle.min).toBe('0')
    expect(middle.max).toBe('10')
    expect(unitOf(middle)).toBeNull()
    const long = screen.getByTestId('retry-long-wait') as HTMLInputElement
    expect(long.value).toBe('45')
    expect(long.min).toBe('1')
    expect(long.max).toBe('1440')
    expect(unitOf(long)).toBe('min')
    expect(screen.getByText(settingsMessages.retry_middle.label)).toBeTruthy()
    expect(screen.getByText(settingsMessages.retry_long_wait.label)).toBeTruthy()
  })
})

/**
 * RD-1140-08: the counts of one group look alike — the retries had no plus and minus beside three
 * neighbours that had them — and an hour stands at its field, not at the end of the label row.
 */
describe('SettingsGeneralTab number fields', () => {
  it('gives every count of the queue plus and minus, the retries included', () => {
    mount()

    for (const label of [
      settingsMessages.active_files.label, settingsMessages.chunks.label,
      settingsMessages.connections_per_host.label, settingsMessages.retries.label
    ]) {
      expect(screen.getByLabelText(label).hasAttribute('data-steppers'), label).toBe(true)
    }
  })

  it('gives the rounds of the automatic retry plus and minus like its interval', () => {
    mount({ auto_retry_failed: true })

    expect(screen.getByTestId('auto-retry-interval').hasAttribute('data-steppers')).toBe(true)
    expect(screen.getByTestId('auto-retry-rounds').hasAttribute('data-steppers')).toBe(true)
  })

  it('puts the hours at their fields and leaves a count without a unit', () => {
    mount({ auto_retry_failed: true, auto_remove_finished: true })

    expect(unitOf(screen.getByTestId('auto-retry-interval'))).toBe('h')
    expect(unitOf(screen.getByLabelText(settingsMessages.auto_remove.delay_label))).toBe('h')
    expect(unitOf(screen.getByTestId('auto-retry-rounds'))).toBeNull()
  })

  it('takes 0 hours for removing finished packages at once', () => {
    mount({ auto_remove_finished: true, auto_remove_delay_hours: 0 })

    expect(screen.getByLabelText(settingsMessages.auto_remove.delay_label).getAttribute('min')).toBe('0')
    expect(settingsMessages.auto_remove.delay_description).toContain('0–720')
  })
})

/**
 * RD-1120-21: General keeps the queue and its retries. The NNTP limits went to Usenet, the speed
 * and upload limits to Bandwidth, the storage capacity to Storage & rules, the UI port and the
 * admin login to Security — each field on one page only. RD-1120-23 took mirror detection to the
 * LinkGrabber page and the import history to System.
 */
describe('SettingsGeneralTab after the move by topic', () => {
  it('keeps the queue, the retries and their neighbours', () => {
    mount()

    for (const label of [
      settingsMessages.active_files.label, settingsMessages.sequential_packages.label, settingsMessages.chunks.label,
      settingsMessages.connections_per_host.label, settingsMessages.retries.label, settingsMessages.auto_retry.label,
      settingsMessages.auto_remove.label, settingsMessages.sha256.label
    ]) {
      expect(screen.getByText(label), label).toBeTruthy()
    }
    expect(screen.getByRole('heading', { name: settingsMessages.headers.general.title })).toBeTruthy()
  })

  it('no longer shows a field that moved to another page', () => {
    const { container } = mount()

    for (const label of [
      settingsMessages.nntp_connections.label, settingsMessages.nntp_parallel_files.label,
      settingsMessages.speed_limit.label, settingsMessages.upload_limit.label, settingsMessages.ui_port.label,
      settingsMessages.storage.title, settingsMessages.storage.minimum_free.label, settingsMessages.storage.collision.label,
      settingsMessages.admin_login.label, settingsMessages.mirrors.label, settingsMessages.import_history.label
    ]) {
      expect(screen.queryByText(label), label).toBeNull()
    }
    for (const anchor of ['general.speed_limit', 'general.ui_port', 'general.minimum_free', 'general.collision', 'general.admin_login', 'general.mirrors']) {
      expect(container.querySelector(`[data-settings-anchor="${anchor}"]`), anchor).toBeNull()
    }
  })

  it('names neither the port nor the password in its header', () => {
    for (const text of [settingsMessages.headers.general.title, settingsMessages.headers.general.description]) {
      expect(text).not.toMatch(/port|password/i)
    }
  })

  it('renders without an axe violation', async () => {
    const { container } = mount()
    expect(await axeViolations(container)).toBe('')
  })
})
