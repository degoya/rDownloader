import { describe, expect, it } from 'vitest'

import { appendTransferRateHistory, averageTransferRate } from './transferRates'

describe('transfer rate history', () => {
  it('keeps a rolling two-minute graph window', () => {
    const history = appendTransferRateHistory([
      { measuredAt: 0, bytesPerSecond: 100, active: true },
      { measuredAt: 1_000, bytesPerSecond: 200, active: true }
    ], { measuredAt: 121_000, bytesPerSecond: 300, active: true })

    expect(history).toEqual([{ measuredAt: 121_000, bytesPerSecond: 300, active: true }])
  })

  it('honours a window given by the caller', () => {
    const history = appendTransferRateHistory([
      { measuredAt: 0, bytesPerSecond: 100, active: true },
      { measuredAt: 9_000, bytesPerSecond: 200, active: true }
    ], { measuredAt: 10_000, bytesPerSecond: 300, active: true }, 5_000)

    expect(history.map(point => point.bytesPerSecond)).toEqual([200, 300])
  })
})

/** RD-1730-07: the area under the curve by its length; RD-1740-08: only where a download ran. */
describe('the average while a download ran', () => {
  /** `[second, rate, active]`; a sample is active unless it says otherwise. */
  const points = (...samples: [number, number, boolean?][]) =>
    samples.map(([second, rate, active = true]) => ({ measuredAt: second * 1_000, bytesPerSecond: rate, active }))

  it('is the rate itself while the rate holds', () => {
    expect(averageTransferRate(points([0, 250], [1, 250], [2, 250]))).toBe(250)
  })

  it('weighs each rate by the time it stood for', () => {
    // One second at 100, one from 100 to 300, then ten at 300: (100 + 200 + 3000) / 12.
    expect(averageTransferRate(points([0, 100], [1, 100], [2, 300], [12, 300]))).toBe(275)
  })

  it('leaves out the time when nothing ran, before, between and after', () => {
    expect(averageTransferRate(points(
      [0, 0, false], [60, 0, false],
      [61, 400], [71, 400],
      [72, 0, false], [80, 0, false],
      [81, 100], [91, 100],
      [92, 0, false], [100, 0, false]
    ))).toBe(250)
  })

  it('counts a download that hangs', () => {
    expect(averageTransferRate(points([0, 400], [10, 400], [10, 0], [20, 0]))).toBe(200)
  })

  it('is the sample itself for a download seen only once', () => {
    expect(averageTransferRate(points([5, 700]))).toBe(700)
    expect(averageTransferRate(points([4, 0, false], [5, 700], [6, 0, false]))).toBe(700)
  })

  it('is no figure when nothing ran', () => {
    expect(averageTransferRate([])).toBeNull()
    expect(averageTransferRate(points([0, 0, false], [10, 0, false]))).toBeNull()
  })
})
