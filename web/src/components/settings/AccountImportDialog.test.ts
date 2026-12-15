/**
 * RD-1590-01: *Import accounts…* previews another program's account file, ticks what can be
 * taken over and was switched on there, and takes the chosen ones over with the same file
 * again. A folder sends only its account file.
 */
import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import network from '@/locales/en/network.json'
import server from '@/locales/en/server.json'
import { mountComponent } from '@/test/mount'

const post = vi.fn()
vi.mock('@/api/client', () => apiClientMock({
  POST: (...args: unknown[]) => post(...args),
  responseError: () => 'refused'
}))

const { default: AccountImportDialog } = await import('./AccountImportDialog.vue')
const { ACCOUNT_FILE_NAME, accountFileInFolder } = await import('@/composables/useAccountImport')

const en = network.account_import
const modal = { UModal: { template: '<div><slot name="body" /><slot name="footer" /></div>' } }

const ENTRIES = [
  { entry: 0, host: 'rapidgator.net', provider: 'rapidgator', provider_name: 'Rapidgator', username: 'user1@example.invalid', enabled: true, status: 'importable', selected: true },
  { entry: 1, host: 'rapidgator.net', provider: 'rapidgator', provider_name: 'Rapidgator', username: 'user2@example.invalid', enabled: false, status: 'importable', selected: false },
  { entry: 2, host: 'real-debrid.com', provider: 'realdebrid', provider_name: 'Real-Debrid', username: 'user3@example.invalid', enabled: true, status: 'needs_sign_in', selected: false }
]

function mountDialog() {
  return mountComponent(AccountImportDialog, { messages: { network, server }, stubs: modal })
}

async function choose(file: File): Promise<void> {
  const input = screen.getByTestId('account-import-file') as HTMLInputElement
  Object.defineProperty(input, 'files', { value: [file], configurable: true })
  await fireEvent.change(input)
}

function sent(call: unknown[]): FormData {
  return (call[1] as { body: FormData }).body
}

beforeEach(() => {
  post.mockReset()
})

describe('AccountImportDialog', () => {
  it('previews the file and ticks only what can be taken over and was switched on', async () => {
    post.mockResolvedValue({ data: { entries: ENTRIES } })
    mountDialog()
    const file = new File(['sealed'], 'accounts.ejs')
    await choose(file)
    await waitFor(() => expect(screen.getAllByTestId('account-import-entry')).toHaveLength(3))
    expect(post).toHaveBeenCalledWith('/api/v1/accounts/import/preview', expect.anything())
    expect(sent(post.mock.calls[0]!).get('file')).toBe(file)
    const boxes = screen.getAllByRole('checkbox')
    expect(boxes.map(box => box.getAttribute('aria-checked') ?? String((box as HTMLInputElement).checked))).toEqual(['true', 'false', 'false'])
    expect(screen.getAllByTestId('account-import-entry')[2]!.innerHTML).toContain(en.status.needs_sign_in)
    expect(screen.getAllByTestId('account-import-entry')[1]!.textContent).toContain(en.was_disabled)
  })

  it('takes the chosen accounts over with the same file again and says what became of them', async () => {
    post.mockResolvedValueOnce({ data: { entries: ENTRIES } })
    const view = mountDialog()
    const file = new File(['sealed'], 'settings.jd2backup')
    await choose(file)
    await waitFor(() => expect(screen.getAllByTestId('account-import-entry')).toHaveLength(3))

    post.mockResolvedValueOnce({
      data: {
        results: [{ entry: 0, outcome: 'created', status: 'importable', account_id: 'a1', code: null, check: { valid: true, premium: true, label: [], traffic_left: null }, check_code: null }]
      }
    })
    await fireEvent.click(screen.getByTestId('account-import-submit'))
    await waitFor(() => expect(screen.getByTestId('account-import-results')).toBeTruthy())
    const [path, request] = post.mock.calls[1]!
    expect(path).toBe('/api/v1/accounts/import')
    const body = (request as { body: FormData }).body
    expect(body.get('file')).toBe(file)
    expect(body.get('entries')).toBe('[0]')
    expect(body.get('check')).toBe('true')
    expect(screen.getByTestId('account-import-results').textContent).toContain('Rapidgator (user1@example.invalid): taken over and checked')
    expect(view.emitted('imported')).toHaveLength(1)
  })

  it('shows the refusal of a damaged file', async () => {
    post.mockResolvedValue({ error: { code: 'account_import.padding_invalid' } })
    mountDialog()
    await choose(new File(['x'], 'accounts.ejs'))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('refused'))
    expect(screen.queryByTestId('account-import-preview')).toBeNull()
  })
})

describe('accountFileInFolder', () => {
  function inFolder(path: string): File {
    const file = new File(['x'], path.split('/').pop()!)
    Object.defineProperty(file, 'webkitRelativePath', { value: path })
    return file
  }

  it('finds the account file in the program folder or its cfg folder, and nothing else', () => {
    const wanted = inFolder(`Program/cfg/${ACCOUNT_FILE_NAME}`)
    expect(accountFileInFolder([inFolder('Program/cfg/other.json'), wanted])).toBe(wanted)
    const fromCfg = inFolder(`cfg/${ACCOUNT_FILE_NAME}`)
    expect(accountFileInFolder([fromCfg])).toBe(fromCfg)
    expect(accountFileInFolder([inFolder(`Program/cfg/${ACCOUNT_FILE_NAME}.backup`)])).toBeNull()
  })
})
