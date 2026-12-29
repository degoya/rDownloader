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
 * The average rate over the time the graph shows (RD-1730-07): the area under the drawn curve by
 * its length. Not the mean of the samples: a tab in the background samples less often, and each
 * sample then stands for more time. Times at rest count, as they do in the curve.
 */
export function averageTransferRate(points: readonly TransferRateHistoryPoint[]): number {
  const first = points[0]
  const last = points.at(-1)
  if (!first || !last) return 0
  const span = last.measuredAt - first.measuredAt
  if (span <= 0) return last.bytesPerSecond
  let area = 0
  for (let index = 1; index < points.length; index++) {
    const from = points[index - 1]!
    const to = points[index]!
    area += (from.bytesPerSecond + to.bytesPerSecond) / 2 * (to.measuredAt - from.measuredAt)
  }
  return area / span
}
