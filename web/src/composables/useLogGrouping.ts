import { useLocalStorage } from '@vueuse/core'
import type { Ref } from 'vue'

import type { LogRecord } from '@/api/types'

/** Equal log messages, newest first; a message that came once is a group of one. */
export interface LogGroup {
  /** The id of the newest record: stable while older pages are loaded behind it. */
  id: number
  records: LogRecord[]
  /** When the message came first and last, among the records loaded. */
  first: string
  last: string
}

/**
 * Whether the log draws equal messages as one row (RD-1730-08): a display choice of this
 * browser. On by default: one warning repeated for every file hides everything beside it.
 */
export function useLogGrouping(): Ref<boolean> {
  return useLocalStorage('rdownloader-log-grouping', true)
}

/**
 * Groups records of the same level, component, code and message, wherever they stand in the
 * list: two downloads that fail side by side write their warnings by turns. Fields and
 * correlation ids may differ and stay on the single records. A group stands where its newest
 * record stood.
 */
export function groupRecords(records: LogRecord[]): LogGroup[] {
  const groups = new Map<string, LogGroup>()
  for (const record of records) {
    const key = JSON.stringify([record.level, record.component, record.code ?? null, record.message])
    const group = groups.get(key)
    if (group) {
      group.records.push(record)
      group.first = record.recorded_at
    } else {
      groups.set(key, { id: record.id, records: [record], first: record.recorded_at, last: record.recorded_at })
    }
  }
  return [...groups.values()]
}

/** The badge colour of a log level. */
export function levelColor(level: LogRecord['level']): 'error' | 'warning' | 'primary' | 'neutral' {
  if (level === 'error') return 'error'
  if (level === 'warn') return 'warning'
  if (level === 'info') return 'primary'
  return 'neutral'
}
