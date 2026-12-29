/**
 * The speed graph's average and its limit line (RD-1730-07): both named in words, the line where
 * the limit really was, and none without a limit.
 */
import { screen } from '@testing-library/vue'
import { describe, expect, it } from 'vitest'

import { mountComponent } from '@/test/mount'
import type { TransferRateHistoryPoint } from '@/utils/transferRates'

import SpeedHistoryChart from './SpeedHistoryChart.vue'

const MIB = 1024 * 1024

/** One sample a second, the last one now. */
function history(rates: number[], limits: (number | null)[] = []): TransferRateHistoryPoint[] {
  return rates.map((rate, index) => ({
    measuredAt: 1_000_000 + index * 1_000,
    bytesPerSecond: rate * MIB,
    active: true,
    limitBytesPerSecond: limits[index] ? limits[index]! * MIB : null
  }))
}

function mount(points: TransferRateHistoryPoint[], compact = false): void {
  mountComponent(SpeedHistoryChart, { props: { currentRate: points.at(-1)?.bytesPerSecond ?? 0, points, compact } })
}

const line = (): string | null => document.querySelector('[data-testid="chart-limit-line"]')?.getAttribute('d') ?? null
/** The y of every level the limit line runs on. */
const levels = (): number[] => [...(line() ?? '').matchAll(/(?:M [\d.]+|V) ([\d.]+)/g)].map(match => Number(match[1]))

describe('SpeedHistoryChart', () => {
  it('names the average of the shown time beside the peak', () => {
    mount(history([10, 20, 30]))
    expect(screen.getByTestId('chart-average').textContent).toBe('Average 20.0 MiB/s')
    expect(screen.getByRole('img').getAttribute('aria-label')).toBe('Download speed over the last two minutes. Currently 30.0 MiB/s, average 20.0 MiB/s, peak 30.0 MiB/s.')
  })

  it('names no average while nothing ran in the shown time', () => {
    mount(history([0, 0, 0]).map(point => ({ ...point, active: false })))
    expect(screen.getByTestId('chart-average').textContent).toBe('Average —')
    expect(screen.getByRole('img').getAttribute('aria-label')).toContain('average —')
  })

  it('draws and names the limit in force, inside the chart even while nothing comes near it', () => {
    mount(history([1, 1, 1], [25, 25, 25]))
    expect(screen.getByTestId('chart-limit').textContent).toContain('Limit 25.0 MiB/s')
    expect(levels()).toHaveLength(1)
    expect(levels()[0]).toBeGreaterThan(0)
    expect(screen.getByRole('img').getAttribute('aria-label')).toContain('limit 25.0 MiB/s')
  })

  it('steps where the schedule changed the limit, and names the one that holds now', () => {
    mount(history([5, 5, 5, 5], [10, 10, 20, 20]))
    const [before, after] = levels()
    // Twice the limit is twice as high above the ground line at 96.
    expect(96 - after!).toBeCloseTo(2 * (96 - before!), 0)
    expect(screen.getByTestId('chart-limit').textContent).toContain('20.0 MiB/s')
  })

  it('has no line and no label without a limit, and a gap where there was none', () => {
    mount(history([5, 5]))
    expect(line()).toBeNull()
    expect(screen.queryByTestId('chart-limit')).toBeNull()
  })

  it('ends the line where the limit was lifted', () => {
    mount(history([5, 5, 5], [10, null, null]))
    expect(line()).toMatch(/^M [\d.]+ [\d.]+ H [\d.]+$/)
    expect(screen.queryByTestId('chart-limit')).toBeNull()
  })

  it('leaves the line out of the status bar\'s small chart and says the figures there', () => {
    mount(history([1, 1], [25, 25]), true)
    expect(line()).toBeNull()
    expect(document.querySelector('figure')?.getAttribute('title')).toContain('limit 25.0 MiB/s')
  })
})
