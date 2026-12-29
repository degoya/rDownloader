/**
 * The speed per hoster (RD-1750-02): the figures as the service sent them, its verdict in words,
 * and no name for the addresses it does not know.
 */
import { screen } from '@testing-library/vue'
import { describe, expect, it, vi } from 'vitest'

import type { HosterSpeed, HosterSpeedEntry, HosterSpeedVerdict } from '@/api/hosterSpeed'
import stats from '@/locales/en/stats.json'
import { axeViolations } from '@/test/axe'
import { mountComponent } from '@/test/mount'

vi.mock('@/composables/useAccountProviders', () => ({
  useAccountProviders: () => ({ providerName: (slug: string) => slug === 'realdebrid' ? 'Real-Debrid' : slug })
}))

const { default: HosterSpeedCard } = await import('./HosterSpeedCard.vue')

const VALUES = { bytes: 1_073_741_824, seconds: 120, average_bytes_per_second: 1_048_576, peak_bytes_per_second: 2_097_152, limited_seconds: 0, braked_seconds: 0 }

function entry(verdict: HosterSpeedVerdict, hoster: string | null = `${verdict}.example`, via: string | null = null): HosterSpeedEntry {
  return { ...VALUES, hoster, via, verdict }
}

function speed(hosters: HosterSpeedEntry[]): HosterSpeed {
  return { range: 'week', since: '2026-12-22', overall: { ...VALUES, peak_bytes_per_second: 4_194_304 }, hosters }
}

function mount(hosters: HosterSpeedEntry[]) {
  return mountComponent(HosterSpeedCard, { props: { speed: speed(hosters) }, messages: { stats } })
}

describe('HosterSpeedCard', () => {
  it('draws average, highest speed and volume, and everything together above them', () => {
    mount([entry('line_full')])
    const row = screen.getByText('line_full.example').closest('tr')
    expect(row?.textContent).toContain('1.0 MiB/s')
    expect(row?.textContent).toContain('2.0 MiB/s')
    expect(row?.textContent).toContain('1.0 GiB')
    expect(screen.getByTestId('hoster-speed-overall').textContent).toContain('4.0 MiB/s')
  })

  it.each(['too_little', 'own_limit', 'nothing_to_compare', 'line_full', 'hoster_slower'] as const)('words the verdict %s', (verdict) => {
    mount([entry(verdict)])
    expect(screen.getByText(stats.hosters.verdicts[verdict])).toBeTruthy()
  })

  it('names the service that delivered, and no unknown server', async () => {
    const { container } = mount([entry('hoster_slower', 'one.example', 'realdebrid'), entry('too_little', null)])
    expect(screen.getByText('via Real-Debrid')).toBeTruthy()
    expect(screen.getByText(stats.hosters.other)).toBeTruthy()
    expect(await axeViolations(container)).toBe('')
  })
})
