import { screen } from '@testing-library/vue'
import { describe, expect, it } from 'vitest'

import type { TrackerListResponse, TrackerView } from '@/api/types'
import torrent from '@/locales/en/torrent.json'
import { mountComponent } from '@/test/mount'

import TorrentTrackerList from './TorrentTrackerList.vue'

function tracker(id: string, extra: Partial<TrackerView>): TrackerView {
  return {
    id, url: `http://${id}.example/announce`, tier: 0, origin: 'metadata', last_announce_at: null,
    last_error: null, scrape: null, scrape_stale: false, blocked: null, ...extra
  }
}

function mount(trackers: TrackerView[]) {
  const list: TrackerListResponse = { trackers, editable: true }
  return mountComponent(TorrentTrackerList, { messages: { torrent }, props: { trackers: list } })
}

describe('TorrentTrackerList', () => {
  it('says once why trackers are left out, and marks each of them', () => {
    mount([
      tracker('one', { blocked: 'local_network', last_error: 'refused' }),
      tracker('two', { blocked: 'local_network' }),
      tracker('three', {})
    ])

    expect(screen.getAllByText(torrent.trackers.blocked_badge)).toHaveLength(2)
    expect(screen.getAllByText(torrent.trackers.blocked.local_network)).toHaveLength(1)
    // An older failure says nothing about a tracker that is not asked.
    expect(screen.queryByText(torrent.trackers.failed)).toBeNull()
  })

  it('keeps quiet while every tracker is asked', () => {
    mount([tracker('one', { last_error: 'refused' })])

    expect(screen.queryByText(torrent.trackers.blocked_badge)).toBeNull()
    expect(screen.getAllByText(torrent.trackers.failed)).toHaveLength(1)
  })
})
