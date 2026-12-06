import { useOverlay } from '@nuxt/ui/composables'

import PackageDeleteModal from '@/components/PackageDeleteModal.vue'

export interface PackageDeleteOptions {
  title: string
  description: string
  /** Several packages: the checkbox's hint speaks of them in the plural. */
  several: boolean
}

export interface PackageDeleteResult {
  confirmed: boolean
  /** Whether every file of the packages goes from disk too, finished ones included. */
  deleteFiles: boolean
}

/**
 * Confirms a package deletion (RD-1530-02).
 *
 * Separate from `useConfirm` for the reason `useResetConfirm` is: the answer carries a second
 * decision, whether the finished files go from disk too, which a plain boolean cannot.
 */
export function usePackageDeleteConfirm(): (options: PackageDeleteOptions) => Promise<PackageDeleteResult> {
  const overlay = useOverlay()
  const modal = overlay.create(PackageDeleteModal)

  return async (options: PackageDeleteOptions): Promise<PackageDeleteResult> => {
    const instance = modal.open(options)
    const result = await instance.result as PackageDeleteResult | undefined
    return result ?? { confirmed: false, deleteFiles: false }
  }
}
