/**
 * API tokens, checked on the four things that decide what a minted token can do.
 *
 * This card mints bearer tokens for the MCP endpoint, so the failures worth a test are the ones
 * that hand out more reach than the reader meant to, or that make a correct token look broken.
 */
import { fireEvent, screen, waitFor, within } from '@testing-library/vue'
import { describe, expect, it, vi } from 'vitest'
import { apiClientMock, confirmMock, toastMock } from '@/test/mocks'

import common from '@/locales/en/common.json'
import en from '@/locales/en/system.json'
import { axeViolations } from '@/test/axe'
import { mountComponent } from '@/test/mount'

import SettingsMcpAccess from './SettingsMcpAccess.vue'

const AREAS = [
  { scope: 'api:read', sensitive: false, operations: 40, implies: [] },
  { scope: 'api:config', sensitive: true, operations: 12, implies: ['api:read'] }
]

const post = vi.fn(async () => ({
  data: { bearer: 'rdp_secret', token: { id: 't1', label: 'Claude', scopes: ['api:read'], created_at: '2026-09-18T10:00:00Z' } }
}))

vi.mock('@/api/client', () => apiClientMock({
  GET: vi.fn(async (path: string) => ({ data: path.endsWith('/scopes') ? AREAS : [] })),
  POST: (...args: unknown[]) => post(...(args as [])),
  PATCH: vi.fn(async () => ({ data: { id: 't1', label: 'Claude', scopes: ['api:read'], created_at: '2026-09-18T10:00:00Z', calls_per_minute: 30 } })),
  PUT: vi.fn(async () => ({ data: { id: 't1', label: 'Claude', scopes: ['api:read'], created_at: '2026-09-18T10:00:00Z', calls_per_minute: 60 } })),
  DELETE: vi.fn(async () => ({ data: { message: 'gone' } })),
  responseError: () => 'failed'
}))

vi.mock('@/composables/useConfirm', () => confirmMock())
vi.mock('@nuxt/ui/composables', () => toastMock({ answer: true }))

function mount() {
  return mountComponent(SettingsMcpAccess, { messages: { system: en } })
}

describe('SettingsMcpAccess', () => {
  /** A form that opens on "everything" is a form whose default everybody keeps. */
  it('opens on the reading area alone, not on everything', async () => {
    mount()
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2))
    const [read, config] = screen.getAllByRole('checkbox') as HTMLInputElement[]
    expect(read?.checked).toBe(true)
    expect(config?.checked).toBe(false)
  })

  /** RD-1480-06: what an assistant's provider gets to see stands where the areas are chosen. */
  it('says before a token is made that the assistant\'s provider processes the answers', async () => {
    mount()
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2))
    expect(screen.getByText(en.mcp.data_flow_hint)).toBeTruthy()
  })

  it('warns only once a sensitive area is actually chosen', async () => {
    mount()
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2))
    expect(screen.queryByText(en.mcp.sensitive_warning)).toBeNull()

    await fireEvent.click(screen.getAllByRole('checkbox')[1] as HTMLElement)
    await waitFor(() => expect(screen.getByText(en.mcp.sensitive_warning)).toBeTruthy())
  })

  /**
   * Clients that read the header out of an environment variable want `Bearer <token>` in it.
   * Offering the raw token invites the failure that is indistinguishable from a broken server.
   */
  it('offers the header with its Bearer prefix, not the bare token', async () => {
    mount()
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2))
    await fireEvent.submit(document.querySelector('form') as HTMLFormElement)
    await waitFor(() => expect(screen.getByDisplayValue('rdp_secret')).toBeTruthy())
    expect(screen.getByDisplayValue('Bearer rdp_secret')).toBeTruthy()
  })

  /** RD-1110-07: "never" is the default, and the request then carries no expiry. */
  it('mints a token that never expires unless a duration is chosen', async () => {
    post.mockClear()
    mount()
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2))
    expect(screen.getByText(en.token_expiry.label)).toBeTruthy()
    await fireEvent.submit(document.querySelector('form') as HTMLFormElement)
    await waitFor(() => expect(post).toHaveBeenCalled())
    const [, options] = post.mock.calls[0] as unknown as [string, { body: { expires_in_days?: number | null } }]
    expect(options.body.expires_in_days).toBeNull()
  })

  /** RD-1200-04: no limit unless one is typed, and a typed one travels with the request. */
  it('mints without a call limit unless one is typed', async () => {
    post.mockClear()
    mount()
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2))
    await fireEvent.submit(document.querySelector('form') as HTMLFormElement)
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1))
    const [, first] = post.mock.calls[0] as unknown as [string, { body: { calls_per_minute?: number | null } }]
    expect(first.body.calls_per_minute).toBeNull()

    await fireEvent.update(screen.getByTestId('token-rate'), '30')
    await fireEvent.submit(document.querySelector('form') as HTMLFormElement)
    await waitFor(() => expect(post).toHaveBeenCalledTimes(2))
    const [, second] = post.mock.calls[1] as unknown as [string, { body: { calls_per_minute?: number | null } }]
    expect(second.body.calls_per_minute).toBe(30)
  })

  it('shows no token at all before one has been minted', async () => {
    mount()
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2))
    expect(screen.queryByText(en.mcp.copy_hint)).toBeNull()
  })
})

/**
 * The areas were a column of hand-built label rows under a `<p>`; they are one `UCheckboxGroup`
 * now, so the group carries its own name and each area its checked state (RD-150-11).
 */
describe('SettingsMcpAccess areas as a group', () => {
  // RD-1120-14 (RD-150-11): the token form with its area chips.
  it('renders without an axe violation', async () => {
    const { container } = mount()
    const group = await screen.findByRole('group', { name: en.mcp.scopes_label })
    await waitFor(() => expect(within(group).getAllByRole('checkbox')).toHaveLength(2))
    expect(await axeViolations(container)).toBe('')
  })

  it('names the areas as one group, each area a checkbox named by the area', async () => {
    mount()
    const group = await screen.findByRole('group', { name: en.mcp.scopes_label })
    await waitFor(() => expect(within(group).getAllByRole('checkbox')).toHaveLength(2))
    expect(within(group).getByRole('checkbox', { name: en.mcp.areas.read.name })).toBeTruthy()
  })

  it('ends the form with the create action, after the areas it depends on', async () => {
    mount()
    const group = await screen.findByRole('group', { name: en.mcp.scopes_label })
    const create = screen.getByRole('button', { name: en.mcp.submit })
    expect(group.compareDocumentPosition(create) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(create.getAttribute('type')).toBe('submit')
  })

  it('edits a token\'s areas in a group of its own and leaves with the cross', async () => {
    const { api } = await import('@/api/client')
    vi.mocked(api.GET).mockImplementation(async (path: string) => ({
      data: path.endsWith('/scopes')
        ? AREAS
        : [{ id: 't1', label: 'Claude', scopes: ['api:read'], created_at: '2026-09-18T10:00:00Z' }]
    }) as never)
    mount()
    await fireEvent.click(await screen.findByRole('button', { name: en.mcp.edit.label }))
    expect(screen.getAllByRole('group', { name: en.mcp.scopes_label })).toHaveLength(2)
    await fireEvent.click(screen.getByRole('button', { name: common.actions.cancel_edit }))
    expect(screen.getAllByRole('group', { name: en.mcp.scopes_label })).toHaveLength(1)
  })

  /** RD-1750-06: fewer areas are nothing to confirm, one more is a new way in. */
  it('asks for the password only while the edited token would gain an area', async () => {
    const { api } = await import('@/api/client')
    vi.mocked(api.GET).mockImplementation(async (path: string) => ({
      data: path.endsWith('/scopes')
        ? AREAS
        : [{ id: 't1', label: 'Claude', scopes: ['api:read'], created_at: '2026-09-18T10:00:00Z' }]
    }) as never)
    mount()
    await fireEvent.click(await screen.findByRole('button', { name: en.mcp.edit.label }))
    const editor = screen.getAllByRole('group', { name: en.mcp.scopes_label })[1]?.closest('form') as HTMLFormElement
    expect(editor.querySelector('input[type="password"]')).toBeNull()
    await fireEvent.click(within(editor).getAllByRole('checkbox')[1] as HTMLElement)
    const field = editor.querySelector('input[type="password"]') as HTMLInputElement
    await fireEvent.update(field, 'correct-horse-battery')
    await fireEvent.submit(editor)
    await waitFor(() => expect(api.PATCH).toHaveBeenCalledWith('/api/v1/api-tokens/{id}', {
      params: { path: { id: 't1' } },
      body: { scopes: ['api:read', 'api:config'], password: 'correct-horse-battery' }
    }))
  })
})

/** RD-1200-04: a token's limit is shown on its row and changed in its editor. */
describe('SettingsMcpAccess call limits', () => {
  it('shows a limit on the row and saves a changed one through its own route', async () => {
    const { api } = await import('@/api/client')
    vi.mocked(api.GET).mockImplementation(async (path: string) => ({
      data: path.endsWith('/scopes')
        ? AREAS
        : [{ id: 't1', label: 'Claude', scopes: ['api:read'], created_at: '2026-09-18T10:00:00Z', calls_per_minute: 30 }]
    }) as never)
    mount()
    expect(await screen.findByText('At most 30 calls per minute')).toBeTruthy()
    await fireEvent.click(screen.getByRole('button', { name: en.mcp.edit.label }))
    const field = screen.getByTestId('token-edit-rate') as HTMLInputElement
    expect(field.value).toBe('30')

    await fireEvent.update(field, '60')
    await fireEvent.submit(field.closest('form') as HTMLFormElement)
    await waitFor(() => expect(api.PUT).toHaveBeenCalledWith('/api/v1/api-tokens/{id}/limits', {
      params: { path: { id: 't1' } },
      body: { calls_per_minute: 60 }
    }))
    expect(await screen.findByText('At most 60 calls per minute')).toBeTruthy()
  })
})
