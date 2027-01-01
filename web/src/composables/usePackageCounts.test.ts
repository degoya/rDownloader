import { describe, expect, it } from 'vitest'

import type { Download } from '@/api/types'

import { usePackageCounts } from './usePackageCounts'

const file = (state: string, recovery = false): Download =>
  ({ id: Math.random().toString(), state, recovery, file_name: recovery ? 'a.vol000+01.par2' : 'a.rar', committed_bytes: '0', total_bytes: '1' }) as unknown as Download

/** "1/11" was one of two files wanted and nine recovery volumes nobody had asked for. */
describe('the "n of m" of a package row', () => {
  it('leaves files held back out until their turn comes', () => {
    const files = [file('completed'), file('downloading'), ...Array.from({ length: 9 }, () => file('skipped', true))]
    const counts = usePackageCounts(() => files, () => true)
    expect([counts.finished.value, counts.wantedCount.value, counts.heldBackCount.value]).toEqual([1, 2, 9])

    const asked = usePackageCounts(() => [...files.slice(0, 10), file('queued', true)], () => true)
    expect([asked.finished.value, asked.wantedCount.value, asked.heldBackCount.value]).toEqual([1, 3, 8])
  })
})
