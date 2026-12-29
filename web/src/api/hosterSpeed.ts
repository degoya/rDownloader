/** The speed per hoster (RD-1750-02). */
import type { components } from './schema'
import type { StatsRange } from './types'
import { call } from './call'

export type HosterSpeed = components['schemas']['HosterSpeedResponse']
export type HosterSpeedEntry = components['schemas']['HosterSpeedEntry']
/** What the figures suggest about a hoster; an indication, never proof. */
export type HosterSpeedVerdict = components['schemas']['HosterSpeedVerdict']

/** The figures of a range, or `null` when they could not be read. */
export async function readHosterSpeed(range: StatsRange): Promise<HosterSpeed | null> {
  const answer = await call<HosterSpeed>('GET', `/api/v1/stats/hosters?range=${range}`)
  return answer.ok ? answer.data : null
}
