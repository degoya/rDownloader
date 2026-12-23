import { onScopeDispose, ref, watch, type Ref } from 'vue'

/** The longest delay a browser timer takes; anything further ahead stays ahead for this page. */
const MAX_DELAY_MS = 2 ** 31 - 1

/**
 * `time` while it lies ahead, `null` once it has passed (RD-1640-08).
 *
 * The row a time comes from says nothing at the moment it is due, so the component notices by
 * itself, with one timer for the moment instead of a clock that ticks for every row of a list.
 */
export function useUpcoming(time: () => string | null | undefined): Readonly<Ref<string | null>> {
  const upcoming = ref<string | null>(null)
  let timer: ReturnType<typeof setTimeout> | undefined
  watch(time, value => {
    clearTimeout(timer)
    const left = value ? Date.parse(value) - Date.now() : Number.NaN
    upcoming.value = value && left > 0 ? value : null
    if (left > 0 && left <= MAX_DELAY_MS) timer = setTimeout(() => { upcoming.value = null }, left)
  }, { immediate: true })
  onScopeDispose(() => clearTimeout(timer))
  return upcoming
}
