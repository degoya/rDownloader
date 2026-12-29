import { describe, expect, it } from 'vitest'

import type { LogRecord } from '@/api/types'

import { groupRecords } from './useLogGrouping'

function record(id: number, message: string, more: Partial<LogRecord> = {}): LogRecord {
  return {
    id,
    recorded_at: `2026-12-28T10:00:0${id}.000Z`,
    level: 'warn',
    component: 'rd_http',
    code: null,
    correlation_id: null,
    message,
    fields: {},
    ...more
  }
}

describe('groupRecords (RD-1730-08)', () => {
  it('groups equal messages across others between them, with the first and last time', () => {
    const groups = groupRecords([
      record(5, 'slow', { fields: { attempt: '2' } }),
      record(4, 'refused'),
      record(3, 'slow', { correlation_id: 'dl-1' }),
      record(2, 'slow')
    ])
    expect(groups.map(group => [group.id, group.records.map(entry => entry.id)])).toEqual([[5, [5, 3, 2]], [4, [4]]])
    expect(groups[0]).toMatchObject({ first: '2026-12-28T10:00:02.000Z', last: '2026-12-28T10:00:05.000Z' })
  })

  it('keeps another level, component or code apart', () => {
    const groups = groupRecords([
      record(4, 'slow'),
      record(3, 'slow', { level: 'error' }),
      record(2, 'slow', { component: 'rd_ftp' }),
      record(1, 'slow', { code: 'http.slow' })
    ])
    expect(groups).toHaveLength(4)
  })
})
