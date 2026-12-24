import type { Download } from '@/api/types'

/** A mirror that nothing but a second copy could come of: it waits, failed, was cancelled or was given up. */
function isLeaving(download: Download): boolean {
  return ['skipped', 'failed', 'cancelled'].includes(download.state)
    || (download.state === 'blocked' && download.last_error?.code === 'download.mirror_handover')
}

/**
 * The mirrors the server takes off the list together with the finished files among `ids`
 * (RD-1650-11), those named in `ids` themselves included. The rule is the scheduler's
 * (`mirrors::goes_with_the_finished_file`); the queue holds every row, so the number is known
 * before anything is sent.
 */
export function leavingMirrors(ids: string[], downloads: Download[]): string[] {
  const wanted = new Set(ids)
  const groupOf = (download: Download): string => JSON.stringify([download.package_id, download.mirror_group])
  const finished = new Set(downloads
    .filter(download => wanted.has(download.id) && download.state === 'completed' && download.mirror_group)
    .map(groupOf))
  return downloads
    .filter(download => download.mirror_group && isLeaving(download) && finished.has(groupOf(download)))
    .map(download => download.id)
}
