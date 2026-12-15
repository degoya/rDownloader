/**
 * Usenet servers taken over from SABnzbd or NZBGet (RD-1590-02): the preview ticks what is ready
 * and switched on, a refused server cannot be ticked, the takeover sends the same file with the
 * chosen keys, and the new servers are tested afterwards.
 */
import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import common from '@/locales/en/common.json'
import server from '@/locales/en/server.json'
import usenet from '@/locales/en/usenet.json'
import { mountComponent } from '@/test/mount'

import UsenetServerImportDialog from './UsenetServerImportDialog.vue'

const calls = vi.hoisted(() => ({ preview: vi.fn(), take: vi.fn(), post: vi.fn() }))

vi.mock('@/api/usenetImport', () => ({
  previewUsenetImport: calls.preview,
  importUsenetServers: calls.take
}))
vi.mock('@/api/client', () => apiClientMock({ POST: calls.post, resultMessage: () => 'ok' }))

function candidate(key: string, overrides: Record<string, unknown> = {}) {
  return {
    key, name: key, host: `${key}.example`, port: 563, tls: true, username: 'user', has_password: true,
    max_connections: 8, priority: 0, enabled: true, quota_bytes: null, status: 'ready', reason: null,
    hints: [], ignored: [], selected: true, existing_id: null, ...overrides
  }
}

const PREVIEW = {
  format: 'sabnzbd',
  servers: [
    candidate('main', { quota_bytes: 1024 ** 3, hints: ['usenet_import.tls_verify_relaxed'] }),
    candidate('mine', { status: 'exists', selected: false, existing_id: 'old' }),
    candidate('broken', { status: 'refused', selected: false, reason: 'usenet_import.password_undecodable' })
  ]
}
const CREATED = { id: 'new-1', name: 'main', host: 'main.example', port: 563, tls: true, username: 'user', has_password: true, proxy_profile_id: null, priority: 0, max_connections: 8, enabled: true }

const modal = { UModal: { template: '<div><slot name="body" /><slot name="footer" /></div>' } }

function mountDialog() {
  return mountComponent(UsenetServerImportDialog, {
    messages: { common, usenet, server },
    props: { open: true, 'onUpdate:open': vi.fn() },
    stubs: modal
  })
}

async function choose(): Promise<File> {
  const input = screen.getByTestId('usenet-import-file') as HTMLInputElement
  const file = new File(['[servers]'], 'sabnzbd.ini')
  Object.defineProperty(input, 'files', { value: [file], configurable: true })
  await fireEvent.change(input)
  return file
}

describe('UsenetServerImportDialog', () => {
  beforeEach(() => {
    calls.preview.mockReset().mockResolvedValue({ ok: true, data: PREVIEW })
    calls.take.mockReset().mockResolvedValue({ ok: true, data: { created: [CREATED], refused: [] } })
    calls.post.mockReset().mockResolvedValue({ data: { message: 'ok' } })
  })

  it('ticks what is ready, never a refused server, and shows why', async () => {
    mountDialog()
    const file = await choose()
    await waitFor(() => expect(calls.preview).toHaveBeenCalledWith(file))
    const main = await screen.findByRole('checkbox', { name: usenet.import.select.replace('{name}', 'main') }) as HTMLInputElement
    const mine = screen.getByRole('checkbox', { name: usenet.import.select.replace('{name}', 'mine') }) as HTMLInputElement
    const broken = screen.getByRole('checkbox', { name: usenet.import.select.replace('{name}', 'broken') }) as HTMLInputElement
    expect(main.checked).toBe(true)
    expect(mine.checked).toBe(false)
    expect(mine.disabled).toBe(false)
    expect(broken.disabled).toBe(true)
    expect(screen.getByText(server.codes['usenet_import.password_undecodable'])).toBeTruthy()
    expect(screen.getByText(server.codes['usenet_import.tls_verify_relaxed'])).toBeTruthy()
  })

  it('takes over the chosen keys with the same file and tests the new server', async () => {
    const view = mountDialog()
    const file = await choose()
    const mine = await screen.findByRole('checkbox', { name: usenet.import.select.replace('{name}', 'mine') })
    await fireEvent.click(mine)
    await fireEvent.click(screen.getByTestId('usenet-import-confirm'))
    await waitFor(() => expect(calls.take).toHaveBeenCalledWith(file, ['main', 'mine']))
    await waitFor(() => expect(calls.post).toHaveBeenCalledWith('/api/v1/usenet/servers/{id}/test', { params: { path: { id: 'new-1' } } }))
    expect(view.emitted('imported')?.[0]).toEqual([[CREATED]])
    expect(await screen.findByText(usenet.import.test_ok)).toBeTruthy()
  })

  it('shows a refused file by its code', async () => {
    calls.preview.mockResolvedValue({ ok: false, status: 400, message: { code: 'import.unsafe_name', message: 'unsafe' } })
    mountDialog()
    await choose()
    expect(await screen.findByText(server.codes['import.unsafe_name'])).toBeTruthy()
    expect(screen.queryByTestId('usenet-import-confirm')).toBeNull()
  })
})
