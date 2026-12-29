/**
 * The speed graph's rolling window.
 *
 * The rates themselves are no longer derived here. They used to be smoothed from the change in
 * `committed_bytes` between two `/api/v1/downloads` reads, while the tray agent computed a
 * second, unsmoothed one of its own — two answers to the same question, and a third was only a
 * matter of time. The service measures the rate now and every caller reads that one figure
 * (RD-104-02); what stays here is the per-session graph history, which is a property of this
 * browser tab and of nothing else.
 */
export interface TransferRateHistoryPoint {
  measuredAt: number
  bytesPerSecond: number
  /** Whether a file was being fetched at that moment, however slowly (RD-1740-08). */
  active: boolean
  /** The limit on all downloads in force at that moment; absent or `null` without one (RD-1730-07). */
  limitBytesPerSecond?: number | null
}

/** How far back the graph reaches. */
export const HISTORY_WINDOW_MS = 2 * 60 * 1_000

/** Adds one graph sample and retains only the configured rolling time window. */
export function appendTransferRateHistory(
  previous: readonly TransferRateHistoryPoint[],
  point: TransferRateHistoryPoint,
  windowMilliseconds = HISTORY_WINDOW_MS
): TransferRateHistoryPoint[] {
  const cutoff = point.measuredAt - windowMilliseconds
  return [...previous.filter(sample => sample.measuredAt > cutoff), point]
}

/**
 * The average rate while a download ran, over the time the graph shows; `null` when none did.
 *
 * The area under the drawn curve by its length (RD-1730-07), not the mean of the samples: a tab in
 * the background samples less often, and each sample then stands for more time. Only the time
 * between two samples with a download at work counts (RD-1740-08), so a pause before, between or
 * after downloads takes nothing off. One that hangs is at work, and its zero counts.
 */
export function averageTransferRate(points: readonly TransferRateHistoryPoint[]): number | null {
  let area = 0
  let span = 0
  for (let index = 1; index < points.length; index++) {
    const from = points[index - 1]!
    const to = points[index]!
    if (!from.active || !to.active) continue
    const time = to.measuredAt - from.measuredAt
    area += (from.bytesPerSecond + to.bytesPerSecond) / 2 * time
    span += time
  }
  if (span > 0) return area / span
  // Seen at work in single samples only: they are all there is to go by.
  const seen = points.filter(point => point.active)
  return seen.length ? seen.reduce((sum, point) => sum + point.bytesPerSecond, 0) / seen.length : null
}
