import { describe, expect, it } from 'vitest'

import { appendTransferRateHistory, averageTransferRate } from './transferRates'

describe('transfer rate history', () => {
  it('keeps a rolling two-minute graph window', () => {
    const history = appendTransferRateHistory([
      { measuredAt: 0, bytesPerSecond: 100 },
      { measuredAt: 1_000, bytesPerSecond: 200 }
    ], { measuredAt: 121_000, bytesPerSecond: 300 })

    expect(history).toEqual([{ measuredAt: 121_000, bytesPerSecond: 300 }])
  })

  it('honours a window given by the caller', () => {
    const history = appendTransferRateHistory([
      { measuredAt: 0, bytesPerSecond: 100 },
      { measuredAt: 9_000, bytesPerSecond: 200 }
    ], { measuredAt: 10_000, bytesPerSecond: 300 }, 5_000)

    expect(history.map(point => point.bytesPerSecond)).toEqual([200, 300])
  })
})

/** RD-1730-07: the average is the area under the curve by its length, not the mean of the samples. */
describe('the average over the shown time', () => {
  const points = (...samples: [number, number][]) => samples.map(([second, rate]) => ({ measuredAt: second * 1_000, bytesPerSecond: rate }))

  it('is the rate itself while the rate holds', () => {
    expect(averageTransferRate(points([0, 250], [1, 250], [2, 250]))).toBe(250)
  })

  it('weighs each rate by the time it stood for', () => {
    // One second at 100, one from 100 to 300, then ten at 300: (100 + 200 + 3000) / 12.
    expect(averageTransferRate(points([0, 100], [1, 100], [2, 300], [12, 300]))).toBe(275)
  })

  it('counts the time at rest', () => {
    expect(averageTransferRate(points([0, 0], [10, 0], [10, 400], [20, 400]))).toBe(200)
  })

  it('is the one sample there is, and nothing without any', () => {
    expect(averageTransferRate(points([5, 700]))).toBe(700)
    expect(averageTransferRate([])).toBe(0)
  })
})
