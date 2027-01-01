/**
 * The cards below the download list: packages counted, their files below, and the bytes wanted.
 */
import { fireEvent, screen } from '@testing-library/vue'
import { describe, expect, it } from 'vitest'

import type { QueueOverview } from '@/api/types'
import common from '@/locales/en/common.json'
import downloads from '@/locales/en/downloads.json'
import { axeViolations } from '@/test/axe'
import { mountComponent } from '@/test/mount'

import QueueOverviewCards from './QueueOverviewCards.vue'

const NONE = { active: 0, queued: 0, paused: 0, blocked: 0, failed: 0, seeding: 0, completed: 0 }
const GIB = 1024n ** 3n

function overview(packages: Partial<typeof NONE>, files: Partial<typeof NONE>, rest: Partial<QueueOverview> = {}): QueueOverview {
  return {
    packages: { ...NONE, ...packages },
    files: { ...NONE, ...files },
    held_back_files: 0,
    total_bytes: String(12n * GIB),
    committed_bytes: String(4n * GIB),
    remaining_bytes: String(8n * GIB),
    ...rest
  }
}

function render(value: QueueOverview, etaSeconds: number | null = 844) {
  return mountComponent(QueueOverviewCards, { messages: { downloads, common }, props: { overview: value, etaSeconds } })
}

/** What a card says, its lines one after the other with a space between. */
function text(container: Element, card: string): string {
  const root = container.querySelector(`[data-card="${card}"]`)
  const lines = root ? [...root.querySelectorAll('*')].filter(node => !node.children.length) : []
  return lines.map(node => node.textContent?.replace(/\s+/g, ' ').trim()).filter(Boolean).join(' ')
}
const shown = (container: Element): (string | null)[] =>
  [...container.querySelectorAll('[data-card]')].map(card => card.getAttribute('data-card'))

describe('the queue cards', () => {
  it('count packages and name the files below', async () => {
    const { container } = render(overview({ queued: 2, active: 2 }, { queued: 4, active: 2, completed: 2 }))

    expect(shown(container)).toEqual(['queued', 'active', 'completed', 'progress'])
    expect(text(container, 'queued')).toBe('Waiting 2 packages 4 files')
    expect(text(container, 'active')).toBe('Active 2 packages 2 files')
    expect(text(container, 'completed')).toBe('Completed 0 packages 2 files completed')
    expect(await axeViolations(container)).toBe('')
  })

  it('show what has arrived of what is to be fetched', () => {
    const { container } = render(overview({ active: 1 }, { active: 1 }))
    expect(text(container, 'progress')).toBe('Overall progress 4.0 of 12.0 GiB 33% 8.0 GiB left About 14:04 min left')
  })

  it('name hours as hours', () => {
    const { container } = render(overview({ active: 1 }, { active: 1 }), 4_444)
    expect(text(container, 'progress')).toContain('About 1:14:04 h left')
  })

  it('put a dash where a size or the speed is unknown', () => {
    const { container } = render(overview({ active: 1 }, { active: 1 }, { total_bytes: null, remaining_bytes: null }), null)
    expect(text(container, 'progress')).toBe('Overall progress 4.0 GiB of — — — left Time left —')
  })

  it('never round a progress up to the whole', () => {
    const { container } = render(overview({ active: 1 }, { active: 1 }, {
      total_bytes: '100000', committed_bytes: '99999', remaining_bytes: '1'
    }))
    expect(text(container, 'progress')).toContain('99%')
  })

  it('count a seeded torrent as done and say that it is seeding', () => {
    const { container } = render(overview({ completed: 1, seeding: 1 }, { completed: 3, seeding: 1 }))
    expect(text(container, 'completed')).toBe('Completed 2 packages 3 files completed 1 seeding')
  })

  it('open the list on what is paused or needs a look', async () => {
    const { container, emitted } = render(overview({ paused: 1, blocked: 1, failed: 1 }, { paused: 2, blocked: 1, failed: 3 }))

    expect(text(container, 'paused')).toBe('Paused 1 package 2 files')
    expect(text(container, 'attention')).toBe('Problems 2 packages 3 files failed 1 file blocked')
    await fireEvent.click(screen.getByRole('button', { name: 'Paused: show in the list' }))
    await fireEvent.click(screen.getByRole('button', { name: 'Problems: show in the list' }))
    expect(emitted('show')).toEqual([['paused'], ['failed']])
  })

  /** The package counts as active, so no package count names the failure: the card still does. */
  it('do not hide a failed file inside a running package', () => {
    const { container } = render(overview({ active: 1 }, { active: 1, failed: 1 }))
    expect(text(container, 'attention')).toBe('Problems 0 packages 1 file failed')
  })
})
