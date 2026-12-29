/**
 * Copying an entry, exporting the list and grouping equal messages (RD-1730-08). What the copy
 * and the file may hold is redacted by the service and tested there; here the page has to use
 * that text and never the row it draws.
 */
import { fireEvent, screen, waitFor, within } from '@testing-library/vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createMemoryHistory, createRouter } from 'vue-router'

import logs from '@/locales/en/logs.json'
import { axeViolations } from '@/test/axe'
import { apiClientMock, toastMock } from '@/test/mocks'
import { mountComponent } from '@/test/mount'

const get = vi.fn()
vi.mock('@/api/client', () => apiClientMock({ GET: (...args: unknown[]) => get(...args) }))
vi.mock('@nuxt/ui/composables', () => toastMock())
vi.mock('@/components/logs/LogLevelPanel.vue', () => ({ default: { name: 'LogLevelPanel', render: () => null } }))

const warning = (id: number) => ({
  id,
  recorded_at: `2026-12-28T10:0${id}:00.000Z`,
  level: 'warn',
  component: 'rd_media',
  code: null,
  correlation_id: null,
  message: 'yt-dlp reported warnings',
  fields: { file: `Erfundener Urlaub ${id}.mkv` },
  copy_text: `entry ${id} WARN rd_media yt-dlp reported warnings\n    file: [removed]`
})

const PAGE = {
  records: [
    warning(4),
    { ...warning(3), message: 'queue started', fields: {}, copy_text: 'entry 3 queue started' },
    warning(2),
    warning(1)
  ],
  full_page: false,
  total: 4,
  captured: 4,
  dropped: 0,
  retention: { records: 20000, days: 14 }
}

async function mountView() {
  const { default: LogsView } = await import('./LogsView.vue')
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: '/logs', component: LogsView }] })
  await router.push('/logs')
  await router.isReady()
  const rendered = mountComponent(LogsView, {
    messages: { logs },
    plugins: [router],
    stubs: { UDashboardNavbar: { props: ['title'], template: '<header><h1>{{ title }}</h1><slot name="right" /></header>' } }
  })
  await screen.findByTestId('log-list')
  return rendered
}

beforeEach(() => {
  localStorage.clear()
  get.mockReset()
  get.mockResolvedValue({ data: PAGE })
})

afterEach(() => {
  vi.unstubAllGlobals()
  Reflect.deleteProperty(document, 'execCommand')
})

describe('LogsView: copy, export, grouping', () => {
  it('copies the text the service redacted, also on a page without a secure connection', async () => {
    let copied = ''
    Object.defineProperty(document, 'execCommand', {
      configurable: true,
      value: () => {
        copied = document.querySelector<HTMLTextAreaElement>('textarea[readonly]')?.value ?? ''
        return true
      }
    })
    await mountView()
    // Plain HTTP: no `navigator.clipboard`, so the copy goes through a selected text area.
    vi.stubGlobal('navigator', { ...navigator, clipboard: undefined })

    // The newest entry stands in the group of its equals.
    await fireEvent.click(screen.getByRole('button', { name: logs.group.expand }))
    const button = within(screen.getByTestId('log-group-entries')).getAllByRole('button', { name: logs.list.copy })[0]!
    await fireEvent.click(button)
    await waitFor(() => expect(button.getAttribute('aria-label')).toBe('Copied'))
    expect(copied).toBe(PAGE.records[0]!.copy_text)
    expect(copied).not.toContain('Urlaub')
  })

  it('links the export of the list and says what the file leaves out', async () => {
    await mountView()
    const link = screen.getByTestId('log-export')
    expect(link.getAttribute('to')).toBe('/api/v1/diagnostics/logs/export')
    expect(document.getElementById(link.getAttribute('aria-describedby')!)?.textContent).toBe(logs.export.hint)
  })

  it('groups equal messages from the start, opens a group, and lists every record once switched off', async () => {
    const { container } = await mountView()
    expect(screen.getAllByTestId('log-message')).toHaveLength(2)
    const group = screen.getByTestId('log-group')
    expect(within(group).getByText('3 entries')).toBeTruthy()

    await fireEvent.click(within(group).getByRole('button', { name: logs.group.expand }))
    const entries = within(group).getByTestId('log-group-entries')
    expect(within(entries).getAllByRole('button', { name: logs.list.copy })).toHaveLength(3)
    expect(await axeViolations(container)).toBe('')
    await fireEvent.click(within(group).getByRole('button', { name: logs.group.collapse }))
    expect(screen.queryByTestId('log-group-entries')).toBeNull()

    const grouping = screen.getByRole('switch', { name: logs.group.switch })
    expect(grouping.getAttribute('aria-checked')).toBe('true')
    await fireEvent.click(grouping)
    expect(screen.getAllByTestId('log-message')).toHaveLength(4)
    expect(screen.queryByTestId('log-group')).toBeNull()
  })
})
