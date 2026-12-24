/**
 * RD-1650-24: a row's checkbox and drag handle name the row. A list read aloud said "Select link"
 * once per row, and nothing told one from the next. One test per component that draws them.
 */
import { screen } from '@testing-library/vue'
import { describe, expect, it, vi } from 'vitest'
import type { Component } from 'vue'
import { apiClientMock, eventStreamMock, toastMock } from '@/test/mocks'

import common from '@/locales/en/common.json'
import frenchCommon from '@/locales/fr/common.json'
import downloads from '@/locales/en/downloads.json'
import linkgrabber from '@/locales/en/linkgrabber.json'
import remote from '@/locales/en/remote.json'
import torrent from '@/locales/en/torrent.json'
import { mountComponent } from '@/test/mount'

vi.mock('@nuxt/ui/composables', () => toastMock())
vi.mock('@/composables/useEventStream', () => eventStreamMock())
vi.mock('@/api/client', () => apiClientMock({ GET: vi.fn(async () => ({ data: [] })) }))

const { default: CollectorCandidateRow } = await import('./CollectorCandidateRow.vue')
const { default: CollectorPackageGroup } = await import('./CollectorPackageGroup.vue')
const { default: DragHandle } = await import('./DragHandle.vue')
const { default: NzbImportGroup } = await import('./NzbImportGroup.vue')
const { default: PackageGroup } = await import('./PackageGroup.vue')
const { default: RemoteFileTree } = await import('./RemoteFileTree.vue')
const { default: TransferCard } = await import('./TransferCard.vue')

const messages = { common, downloads, linkgrabber, remote, torrent }
const created_at = '2026-10-04T10:00:00Z'
const PACKAGE = { id: 'p1', name: 'Some.Release', state: 'queued', priority: 'normal', position: 1, has_password: false, kind: 'http', created_at, enrichment: [] }

const ROWS: [string, Component, Record<string, unknown>, string, string, string][] = [
  ['PackageGroup', PackageGroup, {
    package: PACKAGE, downloads: [], categories: [], selection: 'none', open: false, complete: false, packageRate: 0,
    packageEta: null, dragging: false, canPause: false, canResume: false, controlBusy: null
  }, downloads.package.select_aria, downloads.package.drag_title, 'Some.Release'],
  ['TransferCard', TransferCard, {
    download: { id: 'd1', kind: 'http', state: 'queued', file_name: 'part01.rar', source: 'https://cdn.example/part01.rar', committed_bytes: '0', total_bytes: '100' }
  }, downloads.transfer.select_aria, downloads.transfer.drag_title, 'part01.rar'],
  ['CollectorPackageGroup', CollectorPackageGroup, {
    package: PACKAGE, candidates: [], categories: [], selectedIds: new Set(), enqueuingIds: new Set(), dragging: false, open: false
  }, linkgrabber.package.select, linkgrabber.package.drag_hint, 'Some.Release'],
  ['CollectorCandidateRow', CollectorCandidateRow, {
    candidate: { id: 'c1', batch_id: 'b1', url: 'https://files.example/report.pdf', state: 'online', file_name: 'report.pdf', created_at, priority: 'normal', position: 1 },
    selected: false, busy: false
  }, linkgrabber.candidate.select, linkgrabber.candidate.drag_hint, 'report.pdf'],
  ['NzbImportGroup', NzbImportGroup, {
    item: { id: 'n1', name: 'Some.Nzb', state: 'ready', duplicate: false, error: null, file_count: 1, segment_count: 10, total_bytes: '1000', position: 1, import_mode: 'nzb', created_at },
    categories: [], selected: false, enqueuing: false, deleting: false, dragging: false
  }, linkgrabber.nzb.select, linkgrabber.nzb.drag_hint, 'Some.Nzb']
]

describe('the controls that repeat on every row', () => {
  it.each(ROWS)('%s names its row in the checkbox and the drag handle', (_name, component, props, select, drag, row) => {
    const { container } = mountComponent(component, { messages, props })
    expect(container.querySelector(`[aria-label="${select}: ${row}"]`)).not.toBeNull()
    const handle = container.querySelector('[data-row-handle]')
    expect(handle?.getAttribute('aria-label')).toBe(`${drag} — ${common.a11y.reorder_keys}: ${row}`)
    // The tooltip explains the action; the name beside it is on screen already.
    expect(handle?.getAttribute('title')).toBe(`${drag} — ${common.a11y.reorder_keys}`)
  })

  it('RemoteFileTree names every checkbox by its file or folder', () => {
    mountComponent(RemoteFileTree, {
      messages,
      props: {
        listing: {
          root: '/pub', single_file: false, selected_files: 1, selected_bytes: '32', supports_resume: true,
          entries: [
            { path: 'extras', is_dir: true, size: null, modified: null, included: true },
            { path: 'extras/notes.txt', is_dir: false, size: '32', modified: null, included: true }
          ]
        }
      }
    })
    expect(screen.getByRole('checkbox', { name: 'Select extras' })).toBeTruthy()
    expect(screen.getByRole('checkbox', { name: 'Select notes.txt' })).toBeTruthy()
  })

  it('sets the space French puts before a colon', () => {
    mountComponent(DragHandle, { props: { label: 'Déplacer', name: 'a.bin' }, messages: { common: frenchCommon }, locale: 'fr' })
    expect(screen.getByRole('button').getAttribute('aria-label')).toBe('Déplacer\u00a0: a.bin')
  })
})
