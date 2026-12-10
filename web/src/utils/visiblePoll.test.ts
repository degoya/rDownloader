/**
 * The polls rest in a hidden tab (RD-1560-24): the tick itself asks nothing then, and each of the
 * eight polls that read from the service ticks through it.
 */
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { afterEach, describe, expect, it, vi } from 'vitest'

import { whileVisible } from './visiblePoll'

const sourceRoot = join(dirname(fileURLToPath(import.meta.url)), '..')

/**
 * The polls that ask the service, and how many timers each arms. Clocks that only move a
 * countdown (the queue pause, the power countdown, the captcha dialog) ask nothing; a sign-in or a
 * browser session waited for in another tab (`useAuthFlows`, `useBrowserSessions`) has to go on.
 */
const POLLS: Record<string, number> = {
  'components/TorrentKillSwitchAlert.vue': 1,
  'composables/useDownloadsSummary.ts': 2,
  'components/settings/SettingsReconnectCard.vue': 1,
  'components/bandwidth/BandwidthStatusCard.vue': 1,
  'composables/useExtensionConnection.ts': 1,
  'stores/stats.ts': 1,
  'components/UpdateNotice.vue': 1
}

function setVisibility(state: DocumentVisibilityState): void {
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => state })
}

describe('whileVisible', () => {
  afterEach(() => setVisibility('visible'))

  it('asks nothing while the tab is hidden, and again once it is shown', () => {
    const tick = vi.fn()
    const poll = whileVisible(tick)

    setVisibility('hidden')
    poll()
    expect(tick).not.toHaveBeenCalled()

    setVisibility('visible')
    poll()
    expect(tick).toHaveBeenCalledTimes(1)
  })

  it('wraps the timer of each of the eight polls', () => {
    expect(Object.values(POLLS).reduce((sum, count) => sum + count, 0)).toBe(8)
    for (const [path, count] of Object.entries(POLLS)) {
      const source = readFileSync(join(sourceRoot, path), 'utf8')
      const timers = source.split('\n').filter(line => /setInterval\(/.test(line))
      expect(timers, path).toHaveLength(count)
      for (const line of timers) expect(line, path).toContain('setInterval(whileVisible(')
    }
  })
})
