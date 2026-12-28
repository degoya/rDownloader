/**
 * The setup assistant's restore of a full backup (RD-1720-06): the archive goes up once, the
 * contents come before the restore, only storage locations missing here ask for a folder, and the
 * page goes on by what the restarted service says.
 */
import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import auth from '@/locales/en/auth.json'
import server from '@/locales/en/server.json'
import system from '@/locales/en/system.json'
import wizard from '@/locales/en/wizard.json'
import { describedField, mountComponent, settle } from '@/test/mount'

const calls = vi.hoisted(() => ({
  open: vi.fn(),
  upload: vi.fn(),
  preview: vi.fn(),
  start: vi.fn(),
  close: vi.fn(),
  outcome: vi.fn()
}))
vi.mock('@/api/client', () => apiClientMock())
vi.mock('@/api/setupRestore', () => ({
  openSetupRestore: calls.open,
  uploadSetupArchive: calls.upload,
  previewSetupRestore: calls.preview,
  startSetupRestore: calls.start,
  closeSetupRestore: calls.close,
  setupRestoreOutcome: calls.outcome
}))

const { default: WizardRestore } = await import('./WizardRestore.vue')
const en = wizard.restore

const PREVIEW = {
  archive_name: 'a.rdbackup',
  archive_size: 2048,
  format_version: 3,
  app_version: '1.72.0',
  current_version: '1.72.0',
  from_newer_version: false,
  created_at: '2026-12-27T01:00:00Z',
  parts: [{ kind: 'database', count: 1, size: 1024 }],
  storage_roots: [
    { id: 'here', name: 'Main', path: '/downloads', native: true, exists_here: true, not_checked: false },
    { id: 'gone', name: 'Series', path: '/mnt/series', native: true, exists_here: false, not_checked: false }
  ],
  paths: [],
  categories: 1,
  accounts: 1,
  proxy_profiles: 0,
  usenet_servers: 0,
  subscriptions: 0,
  hotfolders: 0,
  credentials_included: true,
  plugin_trust_rows: 1,
  trusted_keys: [{ id: 'author-v1', fingerprint: 'ab:cd' }],
  partial_transfers: 0,
  plugins_included: true,
  plugins: [
    { id: 'p1', name: '1fichier', version: '1.4.0', enabled: true },
    { id: 'p2', name: 'Other', version: '2.0.0', enabled: false }
  ],
  accesses: [{ kind: 'remote_credential', names: ['NAS'] }],
  second_factor: true,
  left_out: []
}
const REPORT = { ok: true, problems: [] as unknown[] }
const ATTEMPT = { id: 'attempt-1', chunkLimit: 8 }

function mount() {
  return mountComponent(WizardRestore, { messages: { wizard, system, server, auth }, stubs: { UFormField: describedField } })
}

async function choose(content: string, name: string): Promise<File> {
  const file = new File([content], name)
  const input = screen.getByTestId('wizard-restore-file')
  Object.defineProperty(input, 'files', { value: [file], configurable: true })
  await fireEvent.change(input)
  await settle()
  return file
}

async function read(passphrase = 'correct horse battery'): Promise<void> {
  await fireEvent.update(screen.getByTestId('wizard-restore-passphrase'), passphrase)
  await fireEvent.click(screen.getByTestId('wizard-restore-read'))
  await settle()
}

beforeEach(() => {
  for (const call of Object.values(calls)) call.mockReset()
  calls.open.mockResolvedValue({ ok: true, data: ATTEMPT })
  calls.upload.mockResolvedValue({ ok: true, data: null })
  calls.preview.mockResolvedValue({ ok: true, data: { preview: PREVIEW, suggested_storage_path: '/data/downloads' } })
  calls.close.mockResolvedValue(undefined)
})
afterEach(() => vi.useRealTimers())

async function started(report: unknown = REPORT, state = 'restarting'): Promise<ReturnType<typeof mount>> {
  calls.start.mockResolvedValue({ ok: true, data: { state, how: 'self', report } })
  const view = mount()
  await choose('sealed', 'a.rdbackup')
  await read()
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  await fireEvent.click(screen.getByTestId('wizard-restore-start'))
  await vi.advanceTimersByTimeAsync(0)
  return view
}

describe('WizardRestore', () => {
  it('uploads the archive once, however often the passphrase is wrong', async () => {
    calls.preview.mockResolvedValueOnce({ ok: false, error: 'does not open', code: 'backup.restore_passphrase_wrong' })
    mount()
    const file = await choose('sealed', 'a.rdbackup')
    await read('wrong')
    expect(screen.getByTestId('wizard-restore-error').textContent).toContain('does not open')
    await read()

    expect(calls.open).toHaveBeenCalledTimes(1)
    expect(calls.open).toHaveBeenCalledWith(file.size)
    expect(calls.upload).toHaveBeenCalledTimes(1)
    expect(calls.preview).toHaveBeenLastCalledWith(ATTEMPT, null, 'correct horse battery')
    expect(screen.getByTestId('full-restore-plugins').textContent).toContain('1fichier 1.4.0, Other 2.0.0 (off)')
    expect(screen.getByTestId('full-restore-keys').textContent).toContain('author-v1: ab:cd')
    expect(screen.getByTestId('full-restore-accesses').textContent).toContain('NAS')
    expect(screen.getByTestId('full-restore-not-included').textContent)
      .toContain(system.backup.full_restore.preview.not_included.second_factor)
  })

  it('opens another attempt when the one before is over', async () => {
    calls.preview.mockResolvedValueOnce({ ok: false, error: 'over', code: 'backup.setup_attempt_over' })
    mount()
    await choose('sealed', 'a.rdbackup')
    await read()
    await read()
    expect(calls.open).toHaveBeenCalledTimes(2)
    expect(calls.upload).toHaveBeenCalledTimes(2)
  })

  it('reads a path on the machine without an upload', async () => {
    mount()
    const kinds = screen.getByTestId('wizard-restore-kind')
    await fireEvent.click(kinds.querySelector('input[value="path"]') as HTMLInputElement)
    await fireEvent.update(screen.getByTestId('wizard-restore-path'), ' /backup/a.rdbackup ')
    await read()
    expect(calls.open).toHaveBeenCalledWith(null)
    expect(calls.upload).not.toHaveBeenCalled()
    expect(calls.preview).toHaveBeenCalledWith(ATTEMPT, '/backup/a.rdbackup', 'correct horse battery')
  })

  it('says that a settings bundle is not a full backup', async () => {
    mount()
    await choose('{"version":1}', 'settings.json')
    expect(screen.getByTestId('wizard-restore-bundle')).toBeTruthy()
    await read()
    expect(calls.open).not.toHaveBeenCalled()
  })

  it('asks for a folder only where the old one is missing, and signs in after the restart', async () => {
    const view = await started()
    expect(calls.start).toHaveBeenCalledWith(ATTEMPT, 'correct horse battery', [
      { storage_root_id: 'gone', path: '/data/downloads/Series' }
    ], null)
    expect(screen.getByTestId('wizard-restore-running').textContent).toContain(en.running.restarting)

    calls.outcome.mockRejectedValueOnce(new Error('down')).mockResolvedValueOnce('waiting').mockResolvedValue('restored')
    await vi.advanceTimersByTimeAsync(6000)
    const done = screen.getByTestId('wizard-restore-done')
    expect(done.textContent).toContain(en.done.sign_in)
    expect(done.textContent).toContain(en.done.nothing)
    await fireEvent.click(screen.getByTestId('wizard-restore-continue'))
    expect(view.emitted('done')).toHaveLength(1)
    // The attempt belongs to the service that is gone.
    view.unmount()
    expect(calls.close).not.toHaveBeenCalled()
  })

  it('keeps a location on another computer unless somebody names a folder here', async () => {
    const share = { id: 'nas', name: 'NAS', path: '\\\\nas\\media', native: true, exists_here: false, not_checked: true }
    calls.preview.mockResolvedValue({
      ok: true,
      data: { preview: { ...PREVIEW, storage_roots: [share] }, suggested_storage_path: 'C:\\Downloads' }
    })
    await started()
    expect(calls.start).toHaveBeenLastCalledWith(ATTEMPT, 'correct horse battery', [], null)
  })

  it('says that a location on another computer was not checked', async () => {
    const share = { id: 'nas', name: 'NAS', path: '\\\\nas\\media', native: true, exists_here: false, not_checked: true }
    calls.preview.mockResolvedValue({
      ok: true,
      data: { preview: { ...PREVIEW, storage_roots: [share] }, suggested_storage_path: 'C:\\Downloads' }
    })
    mount()
    await choose('sealed', 'a.rdbackup')
    await read()
    const folders = screen.getByTestId('wizard-restore-folders')
    expect(folders.textContent).toContain(en.folders.not_checked)
    expect(folders.textContent).not.toContain(en.folders.missing)
  })

  it('names what is left to do by hand', async () => {
    await started({
      ok: true,
      problems: [{ severity: 'warning', code: 'backup.restore_plugin_untrusted', count: 1, examples: ['Stranger 1.0.0'] }]
    }, 'restart_needed')
    expect(screen.getByTestId('wizard-restore-running').textContent).toContain(en.running.manual)
    calls.outcome.mockResolvedValue('restored')
    await vi.advanceTimersByTimeAsync(2000)
    const done = screen.getByTestId('wizard-restore-done')
    expect(done.textContent).toContain('Stranger 1.0.0')
  })

  it('asks for a sign-in password when the backup has none', async () => {
    calls.start.mockResolvedValueOnce({ ok: false, error: 'no password', code: 'backup.setup_password_needed' })
    mount()
    await choose('sealed', 'a.rdbackup')
    await read()
    expect(screen.queryByTestId('wizard-restore-password')).toBeNull()
    await fireEvent.click(screen.getByTestId('wizard-restore-start'))
    await settle()

    const start = screen.getByTestId('wizard-restore-start') as HTMLButtonElement
    expect(start.disabled).toBe(true)
    await fireEvent.update(screen.getByTestId('wizard-restore-new-password'), 'long enough password')
    await fireEvent.update(screen.getByTestId('wizard-restore-confirm'), 'long enough')
    expect(start.disabled).toBe(true)
    await fireEvent.update(screen.getByTestId('wizard-restore-confirm'), 'long enough password')
    calls.start.mockResolvedValue({ ok: true, data: { state: 'restarting', how: 'self', report: REPORT } })
    await fireEvent.click(start)
    expect(calls.start).toHaveBeenLastCalledWith(ATTEMPT, 'correct horse battery', expect.anything(), 'long enough password')
  })

  it('returns to the start when the service went back to the empty installation', async () => {
    await started()
    calls.outcome.mockResolvedValue('rolled_back')
    await vi.advanceTimersByTimeAsync(2000)
    expect(screen.getByTestId('wizard-restore-error').textContent).toContain(en.rolled_back)
    expect(screen.getByTestId('wizard-restore-read')).toBeTruthy()
  })

  it('keeps following when the answer to the start got lost', async () => {
    calls.start.mockResolvedValue({ ok: false, error: 'gateway timeout', code: null })
    mount()
    await choose('sealed', 'a.rdbackup')
    await read()
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    await fireEvent.click(screen.getByTestId('wizard-restore-start'))
    calls.outcome.mockResolvedValue('restored')
    await vi.advanceTimersByTimeAsync(2000)
    expect(screen.getByTestId('wizard-restore-done')).toBeTruthy()
  })

  it('ends the attempt on the way back', async () => {
    const view = mount()
    await choose('sealed', 'a.rdbackup')
    await read()
    await waitFor(() => expect(screen.getByTestId('wizard-restore-start')).toBeTruthy())
    view.unmount()
    expect(calls.close).toHaveBeenCalledWith(ATTEMPT)
  })
})
