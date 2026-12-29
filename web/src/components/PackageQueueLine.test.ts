/** The word and the icon that tell a running package from a waiting or a held one (RD-1730-06). */
import { screen } from '@testing-library/vue'
import { describe, expect, it, vi } from 'vitest'

import type { DownloadPackage } from '@/api/types'
import type { PackageQueueState } from '@/composables/usePackageQueue'
import downloads from '@/locales/en/downloads.json'
import { mountComponent } from '@/test/mount'
import { toastMock } from '@/test/mocks'

import PackageGroup from './PackageGroup.vue'
import PackageQueueLine from './PackageQueueLine.vue'

vi.mock('@nuxt/ui/composables', () => toastMock())

function mount(state: PackageQueueState, windowTitle?: string): HTMLElement {
  mountComponent(PackageQueueLine, { messages: { downloads }, props: { state, windowTitle }, stubs: { UIcon: { props: ['name'], template: '<i :data-icon="name" />' } } })
  return screen.getByTestId('package-queue-state')
}
const icon = (line: HTMLElement) => line.querySelector('[data-icon]')?.getAttribute('data-icon')

describe('PackageQueueLine', () => {
  it('tells loading, working and waiting apart by word and by icon', () => {
    const seen = ([{ kind: 'loading' }, { kind: 'working' }, { kind: 'waiting', place: 3, waiting: 12 }] as PackageQueueState[]).map((state) => {
      const line = mount(state)
      const result = [line.textContent?.trim(), icon(line)]
      document.body.innerHTML = ''
      return result
    })
    expect(seen.map(([word]) => word)).toEqual(['Downloading', 'Working', 'Waiting · place 3'])
    expect(new Set(seen.map(([, name]) => name)).size).toBe(3)
  })

  it('says in the tooltip what the place means', () => {
    expect(mount({ kind: 'waiting', place: 3, waiting: 12 }).title).toMatch(/^Place 3 of 12 in the queue\. Packages start in this order;/)
  })

  it.each([
    ['paused', undefined, 'Paused'],
    ['queue_paused', undefined, 'Paused'],
    ['start_after', undefined, 'Starts later'],
    ['window', 'Outside its download window, waiting: Mon 22:00', 'Window closed'],
    ['schedule', undefined, 'Paused by schedule'],
    ['accounts', undefined, 'Account limit'],
    ['retry', undefined, 'Retry at']
  ] as const)('names the reason %s instead of a place', (reason, windowTitle, word) => {
    const line = mount({ kind: 'held', reason, until: '2030-01-01T10:00:00Z', host: 'one.example' }, windowTitle)
    expect(line.textContent).toContain(word)
    expect(line.textContent).not.toContain('place')
    expect(line.title).toBeTruthy()
    if (windowTitle) expect(line.title).toBe(windowTitle)
  })
})

describe('the package row', () => {
  function row(queueState?: PackageQueueState): HTMLElement {
    const { container } = mountComponent(PackageGroup, {
      messages: { downloads },
      props: {
        package: { id: 'p', name: 'Release', destination: '/d', priority: 'normal', kind: 'http', category_id: null, enrichment: [] } as unknown as DownloadPackage,
        downloads: [], categories: [], selection: 'none', open: false, complete: false, packageRate: 0, packageEta: null,
        dragging: false, canPause: false, canResume: false, controlBusy: null, queueState
      }
    })
    return container as HTMLElement
  }

  it('marks a package at work with an edge and keeps the state inside its cell', () => {
    const container = row({ kind: 'loading' })
    expect(container.querySelector('.queue-cell-state [data-queue-state="loading"]')).not.toBeNull()
    expect(container.querySelector('section')?.className).toContain('shadow-[inset')
  })

  it('leaves a waiting package without the edge, and a finished one without a word', () => {
    expect(row({ kind: 'waiting', place: 1, waiting: 1 }).querySelector('section')?.className).not.toContain('shadow-[inset')
    document.body.innerHTML = ''
    expect(row().querySelector('[data-testid="package-queue-state"]')).toBeNull()
  })
})
