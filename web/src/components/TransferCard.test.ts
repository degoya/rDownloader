/**
 * Which actions a row offers, per state.
 *
 * Eight predicates spread across this card decide the menu, and both ways of getting one wrong
 * are silent: an action that is offered and cannot work reports a failure the reader did not
 * cause, and one that is withheld leaves a stuck transfer with no way out of the interface.
 * The menu itself is a Nuxt UI dropdown, so the labels are read off the items it is given.
 */
import { fireEvent, screen, within } from '@testing-library/vue'
import { describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock, toastMock } from '@/test/mocks'

import type { Download, DownloadState } from '@/api/types'
import common from '@/locales/en/common.json'
import downloads from '@/locales/en/downloads.json'
import torrent from '@/locales/en/torrent.json'
import { mountComponent, passTime } from '@/test/mount'

import TransferCard from './TransferCard.vue'

vi.mock('@nuxt/ui/composables', () => toastMock({ answer: null }))
// The auth profile selector follows `auth_profile.changed` (RD-1560-19).
vi.mock('@/composables/useEventStream', () => eventStreamMock())
vi.mock('@/api/client', () => apiClientMock({ GET: vi.fn(async () => ({ data: [] })), responseError: () => 'failed' }))

/** Which host a staged resolver version would handle; none unless a test sets one. */
const staged = vi.hoisted(() => ({ host: null as string | null, trial: null as unknown }))
vi.mock('@/composables/useStagedResolvers', () => {
  staged.trial = vi.fn(async () => ({ message: 'pinned', error: null }))
  return {
    useStagedResolvers: () => ({
      stagedFor: (source: string) => staged.host && source.includes(staged.host)
        ? { pluginId: 'p1', name: 'Hoster', version: '2.0.0', domains: [staged.host] }
        : null,
      trial: staged.trial
    })
  }
})

/** The rows "Re-resolve" is resolving right now (RD-1250-05); none unless a test adds one. */
const resolving = vi.hoisted(() => new Set<string>())
vi.mock('@/composables/useReresolve', () => ({
  isResolvingNow: (id: string, packageId?: string) => resolving.has(id) || (packageId !== undefined && resolving.has(packageId))
}))

interface MenuItem { label: string }

/** The labels the dropdown was handed, flattened out of its groups. */
function actionsFor(state: DownloadState): string[] {
  const labels: string[] = []
  mountComponent(TransferCard, {
    messages: { downloads, torrent, common },
    props: {
      download: {
        id: 'd1', kind: 'http', state, file_name: 'release.rar',
        source: 'https://example.invalid/release.rar',
        committed_bytes: '0', total_bytes: '100'
      } as unknown as Download
    },
    stubs: {
      UDropdownMenu: {
        props: ['items'],
        setup(props: { items: MenuItem[][] }) {
          labels.push(...props.items.flat().map(item => item.label))
          return () => null
        }
      }
    }
  })
  return labels
}

interface LinkItem { label: string, to?: string, target?: string, onSelect?: () => void }

/** The menu items for one download, so a case can read `to`/`target` and run `onSelect`. */
function itemsFor(download: Record<string, unknown>): { items: LinkItem[], emitted: () => Record<string, unknown[][]> } {
  const items: LinkItem[] = []
  const view = mountComponent(TransferCard, {
    messages: { downloads, torrent, common },
    props: {
      download: {
        id: 'd1', kind: 'http', state: 'queued', file_name: 'release.rar',
        source: 'https://example.invalid/release.rar',
        committed_bytes: '0', total_bytes: '100',
        ...download
      } as unknown as Download
    },
    stubs: {
      UDropdownMenu: {
        props: ['items'],
        setup(props: { items: LinkItem[][] }) {
          items.push(...props.items.flat())
          return () => null
        }
      }
    }
  })
  return { items, emitted: () => view.emitted() as Record<string, unknown[][]> }
}

/** "Copy link" and "Open source page" (RD-190-21): offered for what the row's data has. */
describe('TransferCard link actions', () => {
  it('copies the row\'s own address in every state', () => {
    for (const state of ['queued', 'downloading', 'failed', 'completed', 'seeding'] as const) {
      expect(actionsFor(state)).toContain(common.actions.copy_link)
    }
    const { items, emitted } = itemsFor({})
    items.find(item => item.label === common.actions.copy_link)?.onSelect?.()
    expect(emitted().copyLinks).toEqual([[['https://example.invalid/release.rar']]])
  })

  it('opens the media page in a new tab, and offers nothing without one', () => {
    expect(itemsFor({}).items.map(item => item.label)).not.toContain(common.actions.open_source_page)

    const { items } = itemsFor({ kind: 'media', media: { page_url: 'https://video.example/watch?v=1' } })
    const open = items.find(item => item.label === common.actions.open_source_page)
    expect(open).toMatchObject({ to: 'https://video.example/watch?v=1', target: '_blank' })
  })
})

describe('TransferCard actions', () => {
  it('offers pause while running and start once it has stopped', () => {
    expect(actionsFor('downloading')).toContain(common.actions.pause)
    expect(actionsFor('downloading')).not.toContain(common.actions.start)

    expect(actionsFor('paused')).toContain(common.actions.start)
    expect(actionsFor('paused')).not.toContain(common.actions.pause)
  })

  /** Renaming a file that is being written would rename it out from under the writer. */
  it('withholds rename while the transfer is running', () => {
    expect(actionsFor('downloading')).not.toContain(common.actions.rename)
    expect(actionsFor('failed')).toContain(common.actions.rename)
  })

  /** Removing a row whose transfer is still running leaves the work without an owner. */
  it('withholds remove while the transfer is running', () => {
    for (const state of ['downloading', 'resolving', 'verifying', 'repairing', 'extracting', 'seeding'] as const) {
      expect(actionsFor(state)).not.toContain(downloads.transfer.remove_aria)
    }
    expect(actionsFor('completed')).toContain(downloads.transfer.remove_aria)
  })

  it('offers no cancel for work that has already stopped for good', () => {
    for (const state of ['completed', 'cancelled', 'seeding'] as const) {
      expect(actionsFor(state)).not.toContain(common.actions.cancel)
    }
    expect(actionsFor('downloading')).toContain(common.actions.cancel)
  })

  /** Seeding stops on its own terms; cancelling it would be a different thing entirely. */
  it('offers stopping the seed only while seeding', () => {
    expect(actionsFor('seeding')).toContain(downloads.transfer.stop_seeding)
    expect(actionsFor('completed')).not.toContain(downloads.transfer.stop_seeding)
  })

  /** "Test with new version" (RD-140-02): only where a loaded staged resolver handles the source. */
  it('offers a trial of the staged resolver version only on a download that is not running', () => {
    const label = downloads.transfer.trial_staged.replace('{name}', 'Hoster').replace('{version}', '2.0.0')
    expect(actionsFor('paused')).not.toContain(label)
    staged.host = 'example.invalid'
    try {
      expect(actionsFor('paused')).toContain(label)
      expect(actionsFor('failed')).toContain(label)
      expect(actionsFor('downloading')).not.toContain(label)
      expect(actionsFor('completed')).not.toContain(label)
    } finally {
      staged.host = null
    }
  })

  it('leaves a completed row nothing to start or pause', () => {
    const labels = actionsFor('completed')
    expect(labels).not.toContain(common.actions.pause)
    expect(labels).not.toContain(common.actions.start)
  })
})

/**
 * The file row and the package header above it share one grid, and since RD-109-30 that grid
 * places nine *named* cells rather than trusting source order — which is what lets the
 * narrowest tier put the state on a second line instead of overrunning the container. A row
 * that stops carrying a cell stops wrapping and starts overlapping, silently.
 */
describe('TransferCard grid cells', () => {
  function renderRow(state: DownloadState, committed = '0') {
    return mountComponent(TransferCard, {
      messages: { downloads, torrent, common },
      props: {
        download: {
          id: 'd1', kind: 'http', state, file_name: 'release.rar',
          source: 'https://example.invalid/release.rar',
          committed_bytes: committed, total_bytes: '100'
        } as unknown as Download
      },
      stubs: { UDropdownMenu: { template: '<div><slot /></div>' } }
    })
  }

  it('carries every named cell of the shared queue row', () => {
    renderRow('downloading')
    const row = document.querySelector('.queue-row') as HTMLElement
    for (const cell of ['handle', 'select', 'expand', 'name', 'state', 'progress', 'size', 'meta', 'actions']) {
      expect(row.querySelector(`.queue-cell-${cell}`), cell).toBeTruthy()
    }
  })

  it('drops the percentage beside a full bar, which says the same thing', () => {
    renderRow('completed', '100')
    expect((document.querySelector('.queue-cell-progress') as HTMLElement).textContent?.trim()).toBe('')
  })

  it('keeps the percentage while the bar is short of the end', () => {
    renderRow('downloading', '40')
    expect((document.querySelector('.queue-cell-progress') as HTMLElement).textContent?.trim()).toBe('40%')
  })
})

/** RD-191-12: when a file is tried again on its own, the card says at what time. */
describe('TransferCard next attempt', () => {
  function card(state: DownloadState, nextRetryAt: string | null) {
    return mountComponent(TransferCard, {
      messages: { downloads, torrent, common },
      props: {
        download: {
          id: 'd1', kind: 'http', state, file_name: 'release.rar',
          source: 'https://example.invalid/release.rar',
          committed_bytes: '0', total_bytes: '100', next_retry_at: nextRetryAt
        } as unknown as Download
      }
    })
  }
  const inAnHour = new Date(Date.now() + 60 * 60 * 1000).toISOString()

  it('shows the time of the retry a waiting file and an automatically retried failed one wait for', () => {
    for (const state of ['retry_wait', 'failed'] as const) {
      const view = card(state, inAnHour)
      const line = view.getByTestId('next-attempt').textContent ?? ''
      expect(line).toContain('Next attempt at')
      expect(line).toMatch(/\d/)
      view.unmount()
    }
  })

  /** RD-1640-08: a file whose drive is missing waits on when its time has come. */
  it('names no time that has passed', async () => {
    const passed = card('retry_wait', new Date(Date.now() - 60_000).toISOString())
    expect(passed.queryByTestId('next-attempt')).toBeNull()
    passed.unmount()
    let view: ReturnType<typeof card> | undefined
    await passTime(61_000, () => { view = card('retry_wait', new Date(Date.now() + 60_000).toISOString()) })
    expect(view?.queryByTestId('next-attempt')).toBeNull()
  })

  it('says nothing without a due time, or once the file is queued again', () => {
    const failed = card('failed', null)
    expect(failed.queryByTestId('next-attempt')).toBeNull()
    failed.unmount()
    const queued = card('queued', inAnHour)
    expect(queued.queryByTestId('next-attempt')).toBeNull()
  })
})

/** RD-1130-02: a queued file held back for its host says which host it waits for. */
describe('TransferCard host wait', () => {
  function card(state: DownloadState, waitingForHost: string | null) {
    return mountComponent(TransferCard, {
      messages: { downloads, torrent, common },
      props: {
        download: {
          id: 'd1', kind: 'http', state, file_name: 'release.rar',
          source: 'https://cdn.example.invalid/release.rar',
          committed_bytes: '0', total_bytes: '100'
        } as unknown as Download,
        waitingForHost
      }
    })
  }

  it('names the host a queued file waits for', () => {
    const view = card('queued', 'cdn.example.invalid')
    expect(view.getByTestId('host-wait').textContent).toContain('Waiting for a connection to cdn.example.invalid')
  })

  it('says nothing without a wait, or once the file runs', () => {
    const queued = card('queued', null)
    expect(queued.queryByTestId('host-wait')).toBeNull()
    queued.unmount()
    const running = card('downloading', 'cdn.example.invalid')
    expect(running.queryByTestId('host-wait')).toBeNull()
  })
})

/** RD-1710-02: a running file that became slow says what slows it down, and only then. */
describe('TransferCard slow reason', () => {
  function card(state: DownloadState, slowReason: 'hoster' | 'drive' | null) {
    return mountComponent(TransferCard, {
      messages: { downloads, torrent, common },
      props: {
        download: {
          id: 'd1', kind: 'http', state, file_name: 'release.rar',
          source: 'https://cdn.example.invalid/release.rar',
          committed_bytes: '10', total_bytes: '100'
        } as unknown as Download,
        slowReason
      }
    })
  }

  it('names the hoster or the drive', () => {
    const hoster = card('downloading', 'hoster')
    expect(hoster.getByTestId('slow-reason').textContent).toContain('The hoster is sending slowly')
    hoster.unmount()
    const drive = card('downloading', 'drive')
    expect(drive.getByTestId('slow-reason').textContent).toContain('The drive is writing slowly')
  })

  it('says nothing without a reason, or once the file no longer runs', () => {
    const fine = card('downloading', null)
    expect(fine.queryByTestId('slow-reason')).toBeNull()
    fine.unmount()
    const paused = card('paused', 'hoster')
    expect(paused.queryByTestId('slow-reason')).toBeNull()
  })
})

/** RD-1540-01: a queued file every account of its hoster is held for says so, and until when. */
describe('TransferCard account wait', () => {
  function card(state: DownloadState, waitingForAccounts: { host: string, until: string } | null) {
    return mountComponent(TransferCard, {
      messages: { downloads, torrent, common },
      props: {
        download: {
          id: 'd1', kind: 'http', state, file_name: 'part1.rar',
          source: 'https://rapidgator.net/file/abc/part1.rar.html',
          committed_bytes: '0', total_bytes: '100'
        } as unknown as Download,
        waitingForAccounts
      }
    })
  }
  const wait = { host: 'rapidgator.net', until: new Date(Date.now() + 60 * 60 * 1000).toISOString() }

  it('names the hoster and when the first account is free again', () => {
    const line = card('queued', wait).getByTestId('account-wait').textContent ?? ''
    expect(line).toContain('Every account for rapidgator.net is at its limit, continues from')
    expect(line).toMatch(/\d/)
  })

  it('says nothing without a wait, or once the file runs', () => {
    const queued = card('queued', null)
    expect(queued.queryByTestId('account-wait')).toBeNull()
    queued.unmount()
    const running = card('downloading', wait)
    expect(running.queryByTestId('account-wait')).toBeNull()
  })
})

/** Recheck and change location (RD-1100-10): torrents only, and a move only where no runner writes. */
describe('TransferCard torrent data actions', () => {
  const labels = (download: Record<string, unknown>): string[] =>
    itemsFor({ kind: 'torrent', source: 'magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567', ...download })
      .items.map(item => item.label)

  it('offers a recheck and a move to a seed and to a paused torrent', () => {
    for (const state of ['seeding', 'paused'] as const) {
      expect(labels({ state })).toContain(torrent.actions.recheck)
      expect(labels({ state })).toContain(torrent.actions.move)
    }
  })

  it('rechecks a running torrent but does not move it', () => {
    expect(labels({ state: 'downloading' })).toContain(torrent.actions.recheck)
    expect(labels({ state: 'downloading' })).not.toContain(torrent.actions.move)
  })

  it('offers neither for a finished torrent or a download that is no torrent', () => {
    expect(labels({ state: 'completed' })).not.toContain(torrent.actions.recheck)
    expect(labels({ state: 'completed' })).not.toContain(torrent.actions.move)
    const plain = itemsFor({ state: 'paused' }).items.map(item => item.label)
    expect(plain).not.toContain(torrent.actions.recheck)
    expect(plain).not.toContain(torrent.actions.move)
  })
})

/** RD-1120-14: the torrent detail views are a radio group, the handle one component, the profile a field. */
describe('TransferCard controls', () => {
  function renderCard(kind: 'http' | 'torrent') {
    return mountComponent(TransferCard, {
      messages: { downloads, torrent, common },
      props: {
        download: {
          id: 'd1', kind, state: 'paused', file_name: 'release.rar',
          source: 'https://example.invalid/release.rar',
          committed_bytes: '0', total_bytes: '100'
        } as unknown as Download
      },
      // The views' own lists are not under test here; the mocked API hands them no real data.
      stubs: { UDropdownMenu: { template: '<div><slot /></div>' }, TorrentFileTree: true, TorrentTrackerList: true, TorrentPeerList: true, TorrentSeedingPolicy: true }
    })
  }

  it('offers the torrent views as radios, the open one checked', async () => {
    renderCard('torrent')
    await fireEvent.click(screen.getByRole('button', { name: downloads.transfer.show_details }))
    const views = await screen.findByRole('group', { name: torrent.tabs.label })
    expect((within(views).getByRole('radio', { name: torrent.tabs.files }) as HTMLInputElement).checked).toBe(true)
    await fireEvent.click(within(views).getByRole('radio', { name: torrent.tabs.trackers }))
    expect((within(views).getByRole('radio', { name: torrent.tabs.trackers }) as HTMLInputElement).checked).toBe(true)
    expect((within(views).getByRole('radio', { name: torrent.tabs.files }) as HTMLInputElement).checked).toBe(false)
  })

  it('moves the row from its drag handle with the arrow keys', async () => {
    const { emitted } = renderCard('http')
    const handle = document.querySelector('[data-row-handle]') as HTMLElement
    expect(handle.getAttribute('draggable')).toBe('true')
    expect(handle.getAttribute('aria-label')).toContain(downloads.transfer.drag_title)
    await fireEvent.keyDown(handle, { key: 'ArrowUp' })
    expect(emitted().move).toEqual([['d1', -1]])
  })

  it('names the authentication profile select by its field label', async () => {
    renderCard('http')
    await fireEvent.click(screen.getByRole('button', { name: downloads.transfer.show_details }))
    expect(await screen.findByLabelText(downloads.transfer.auth_profile)).toBeTruthy()
  })
})

describe('a row being resolved now', () => {
  it('says so in place of its state while the request runs (RD-1250-05)', () => {
    resolving.add('p1')
    try {
      mountComponent(TransferCard, {
        messages: { downloads, torrent, common },
        props: {
          download: {
            id: 'd1', package_id: 'p1', kind: 'http', state: 'paused', file_name: 'release.rar',
            source: 'https://example.invalid/release.rar',
            committed_bytes: '0', total_bytes: '100'
          } as unknown as Download
        }
      })
      expect(screen.getByText(downloads.reresolve.resolving)).toBeTruthy()
    } finally {
      resolving.clear()
    }
  })
})

/** RD-1270-21: an expanded Usenet package shows each running file's connections. */
describe('TransferCard connections', () => {
  function renderFile(kind: 'usenet' | 'http', connections: number | null) {
    return mountComponent(TransferCard, {
      messages: { downloads, torrent, common },
      props: {
        download: {
          id: 'd1', kind, state: 'downloading', file_name: 'release.part01.rar',
          source: 'nzb://release', committed_bytes: '0', total_bytes: '100'
        } as unknown as Download,
        connections
      },
      stubs: { UDropdownMenu: { template: '<div><slot /></div>' } }
    })
  }

  it('shows the connections a running Usenet file holds, named in full', () => {
    renderFile('usenet', 5)
    const glyph = screen.getByTestId('file-connections')
    expect(glyph.textContent?.trim()).toBe('5')
    expect(glyph.getAttribute('aria-label')).toBe('5 connections are working for this file')
    expect(glyph.closest('.queue-cell-meta')).toBeTruthy()
  })

  it('shows nothing for a file without connections or of another transport', () => {
    renderFile('usenet', null)
    expect(screen.queryByTestId('file-connections')).toBeNull()
    renderFile('http', 3)
    expect(screen.queryByTestId('file-connections')).toBeNull()
  })
})
