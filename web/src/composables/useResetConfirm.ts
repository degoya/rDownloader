import { useOverlay } from '@nuxt/ui/composables'

import type { CollisionPolicy } from '@/api/storage'
import ResetConfirmModal from '@/components/ResetConfirmModal.vue'

interface ResetConfirmResult {
  confirmed: boolean
  /** Whether the finished payload should be deleted along with the partial data. */
  deleteFiles: boolean
}

/**
 * Confirms a reset, naming the files it applies to.
 *
 * Separate from `useConfirm` because this dialog answers two questions at once — whether to go
 * ahead, and whether a finished file goes with it — which a plain boolean cannot carry.
 */
export function useResetConfirm(): (files: string[], hasCompleted: boolean, policy?: CollisionPolicy | null) => Promise<ResetConfirmResult> {
  const overlay = useOverlay()
  const modal = overlay.create(ResetConfirmModal)

  return async (files, hasCompleted, policy = null): Promise<ResetConfirmResult> => {
    const instance = modal.open({ files, hasCompleted, policy })
    const result = await instance.result as ResetConfirmResult | undefined
    return result ?? { confirmed: false, deleteFiles: false }
  }
}
