import { describe, expect, it } from 'vitest'

import type { CollectorPackage, LinkCandidate } from '@/api/types'
import common from '@/locales/en/common.json'
import de from '@/locales/de/linkgrabber.json'
import en from '@/locales/en/linkgrabber.json'
import es from '@/locales/es/linkgrabber.json'
import fr from '@/locales/fr/linkgrabber.json'
import { mountComponent } from '@/test/mount'

import CollectorPackageGroup from './CollectorPackageGroup.vue'

/** A button that keeps its props as attributes, so a test can read the label, icon and variant it was given. */
const UButton = { template: '<button v-bind="$attrs" :disabled="$attrs.disabled"><slot /></button>' }

function candidate(state: LinkCandidate['state']): LinkCandidate {
  return {
    id: `candidate-${state}`,
    batch_id: 'batch-1',
    url: 'https://files.example.com/report.pdf',
    state,
    file_name: 'report.pdf',
    created_at: '2026-09-02T10:00:00Z',
    priority: 'normal',
    position: 1
  } as LinkCandidate
}

function renderGroup(candidates: LinkCandidate[]) {
  return mountComponent(CollectorPackageGroup, {
    messages: { linkgrabber: en },
    props: {
      package: { id: 'package-1', name: 'Report', priority: 'normal', has_password: false } as CollectorPackage,
      candidates,
      categories: [],
      selectedIds: new Set<string>(),
      enqueuingIds: new Set<string>(),
      dragging: false,
      open: false
    },
    stubs: { UButton }
  })
}

/** The pair of buttons `design.md` requires: the primary enqueue and its paused variant. */
function actionButtons(container: Element): { enqueue: HTMLButtonElement, paused: HTMLButtonElement } {
  const buttons = [...container.querySelectorAll('button')] as HTMLButtonElement[]
  const enqueue = buttons.find(button => button.getAttribute('aria-label') === en.actions.enqueue)
  const paused = buttons.find(button => button.getAttribute('aria-label') === en.actions.enqueue_paused)
  expect(enqueue).toBeTruthy()
  expect(paused).toBeTruthy()
  return { enqueue: enqueue as HTMLButtonElement, paused: paused as HTMLButtonElement }
}

describe('CollectorPackageGroup', () => {
  // `design.md`: an action with a start-mode variant offers the variant as a second button. The
  // package row offered "Enqueue" alone while the NZB row next to it in the same list offered the
  // pair, so the same list behaved in two ways (RD-107-09).
  it('offers the paused variant beside the enqueue button, with the documented icons', () => {
    const { container } = renderGroup([candidate('online')])
    const { enqueue, paused } = actionButtons(container)

    expect(enqueue.getAttribute('icon')).toBe('i-lucide-arrow-down-to-line')
    expect(paused.getAttribute('icon')).toBe('i-lucide-pause')
    expect(paused.getAttribute('color')).toBe('neutral')
    expect(paused.getAttribute('variant')).toBe('outline')
    expect(paused.getAttribute('title')).toBe(en.package.enqueue_paused_hint)
  })

  // RD-1640-02: a link nobody could check is unknown, not a failure, and says so without colour.
  it('counts unknown links neutrally and failed checks apart from them', () => {
    const { container } = renderGroup([candidate('unsupported'), { ...candidate('unsupported'), id: 'second' }, candidate('error')])
    const parts = [...container.querySelectorAll('span')]
    const unknown = parts.find(part => part.textContent?.trim() === '· 2 unknown') as HTMLElement
    const failed = parts.find(part => part.textContent?.trim() === '· 1 check failed') as HTMLElement

    expect(unknown).toBeTruthy()
    expect(unknown.className).not.toMatch(/warning|error/)
    expect(failed.className).toContain('text-error')
  })

  it('emits enqueuePaused with the package id', async () => {
    const { container, emitted } = renderGroup([candidate('online')])
    const { paused } = actionButtons(container)

    paused.click()
    await Promise.resolve()

    expect(emitted().enqueuePaused).toEqual([['package-1']])
    expect(emitted().enqueue).toBeUndefined()
  })

  // The binding text: "Both are enabled by exactly the same condition." A variant that is dead
  // while the primary works reads as a broken feature.
  it.each([
    ['an enqueueable link', [candidate('online')], false],
    ['a link that failed its check', [candidate('error')], false],
    ['no enqueueable link', [candidate('checking')], true],
    ['no link at all', [], true]
  ])('enables both buttons alike for %s', (_case, candidates, expectedDisabled) => {
    const { container } = renderGroup(candidates as LinkCandidate[])
    const { enqueue, paused } = actionButtons(container)

    expect(enqueue.hasAttribute('disabled')).toBe(expectedDisabled)
    expect(paused.hasAttribute('disabled')).toBe(enqueue.hasAttribute('disabled'))
  })
})

/** "Copy links" (RD-190-21): the header hands the package to the view, which gathers every link. */
describe('CollectorPackageGroup copy links', () => {
  it('names the button and emits the package id', async () => {
    const { container, emitted } = renderGroup([candidate('online')])
    const button = [...container.querySelectorAll('button')].find(item => item.getAttribute('aria-label') === common.actions.copy_links)
    expect(button?.getAttribute('title')).toBe(common.actions.copy_links)
    button?.click()
    await Promise.resolve()
    expect(emitted().copyLinks).toEqual([['package-1']])
  })
})

/** RD-1140-05: the name the package-name rules give it in the queue, shown before it is added. */
describe('CollectorPackageGroup queue name', () => {
  function renderNamed(pkg: Partial<CollectorPackage>) {
    return mountComponent(CollectorPackageGroup, {
      messages: { linkgrabber: en },
      props: {
        package: { id: 'package-1', name: 'Big Buck Bunny', priority: 'normal', has_password: false, ...pkg } as CollectorPackage,
        candidates: [candidate('online')],
        categories: [],
        selectedIds: new Set<string>(),
        enqueuingIds: new Set<string>(),
        dragging: false,
        open: false
      },
      stubs: { UButton }
    })
  }

  it('shows the tidied name and keeps the original in the title', () => {
    const { getByTestId } = renderNamed({ queue_name: 'Big.Buck.Bunny' })
    const name = getByTestId('collector-package-name')
    expect(name.getAttribute('label')).toBe('Big.Buck.Bunny')
    expect(name.getAttribute('title')).toBe(en.package.queue_name_hint.replace('{name}', 'Big Buck Bunny'))
  })

  it('shows the name as it is when the rules leave it alone', () => {
    const { getByTestId } = renderNamed({})
    const name = getByTestId('collector-package-name')
    expect(name.getAttribute('label')).toBe('Big Buck Bunny')
    expect(name.getAttribute('title')).toBe('Big Buck Bunny')
  })
})

/** RD-1630-07: a playlist longer than the probe takes used to end without a word. */
describe('CollectorPackageGroup cut playlist', () => {
  function renderEntry(locale: string, linkgrabber: unknown, media: Record<string, unknown>) {
    return mountComponent(CollectorPackageGroup, {
      messages: { linkgrabber },
      locale,
      props: {
        package: { id: 'package-1', name: 'Long list', priority: 'normal', has_password: false } as CollectorPackage,
        candidates: [candidate('online'), { ...candidate('online'), id: 'entry', media } as unknown as LinkCandidate],
        categories: [],
        selectedIds: new Set<string>(),
        enqueuingIds: new Set<string>(),
        dragging: false,
        open: false
      },
      stubs: { UButton, UBadge: { template: '<span v-bind="$attrs"><slot /></span>' } }
    })
  }

  it.each([['de', de], ['en', en], ['es', es], ['fr', fr]])('says in %s that only the first entries are listed', (locale, catalogue) => {
    const badge = renderEntry(locale, catalogue, { title: 'Video', playlist_limit: 200 }).getByTestId('playlist-cut-badge')
    expect(badge.textContent).toContain('200')
    expect(badge.textContent).not.toContain('linkgrabber.')
    expect(badge.getAttribute('title')).toContain('200')
  })

  it('says nothing about a playlist that is listed whole', () => {
    expect(renderEntry('en', en, { title: 'Video' }).queryByTestId('playlist-cut-badge')).toBeNull()
  })
})
