import { computed, type ComputedRef } from 'vue'

import { useTransfersStore } from '@/stores/transfers'

/**
 * How many files are paused. The action after the last download does not wait for those paused by
 * hand (`is_busy` in `power_service.rs`), so its setting and its countdown name them (RD-1650-24).
 * The list does not say who paused a file; a countdown runs only when nobody but a person did.
 */
export function usePausedFiles(): ComputedRef<number> {
  const transfers = useTransfersStore()
  return computed(() => transfers.downloads.filter(download => download.state === 'paused').length)
}
