import { computed, ref, type ComputedRef, type Ref } from 'vue'

/**
 * A store's own fetch: its flags, and a ticket so only the newest answer lands (WEB-06).
 *
 * Seven stores kept `fetching`, `settled` and `loading` beside `useFetchState`, and only two of
 * them — the transfer list and the LinkGrabber — guarded against answers arriving out of order.
 * In the others an older answer that came in last overwrote a newer one: a filter changed while
 * the previous page was still on its way showed the old filter's records under the new one.
 * `useFetchState` stays the component form; a store also has writes that end in a refresh and a
 * flag the event debounce waits for, which is what this adds.
 */
export interface LatestFetch {
  /** True while a fetch is on its way; the event debounce waits for it. */
  fetching: Ref<boolean>
  /** True once the first fetch has settled, one way or the other. */
  settled: Ref<boolean>
  /**
   * What a view shows in place of an empty list: the **first** fetch alone (RD-104-07). Not
   * `fetching || !settled` (RD-106-19): every write ends in a refresh, and an empty list traded
   * its empty state for the loading surface and back on each of them.
   */
  loading: ComputedRef<boolean>
  /**
   * Runs `request` and hands its result to `apply`, unless a newer `run` started in the
   * meantime. Answers whether it was applied. A rejection reaches the caller; the flags
   * come down either way, so a debounce waiting on `fetching` cannot wait for good.
   */
  run: <T>(request: () => Promise<T>, apply: (result: T) => void) => Promise<boolean>
}

/**
 * The counter under `useLatestFetch`, for a read that needs no flags (RD-1560-36).
 *
 * `begin()` starts a read and answers its check: true while no later `begin()` has happened. A
 * read of several requests asks it after each, and one that must drop the answers still on their
 * way without asking anything (an emptied form) just begins. Seven places kept this counter by
 * hand — two previews, a tester, a store, the LinkGrabber's queue lookup, the palette's search
 * and the hit lists — so it lives here once.
 */
export interface LatestTicket {
  begin: () => () => boolean
}

export function useLatestTicket(): LatestTicket {
  let ticket = 0
  return {
    begin: () => {
      const mine = ++ticket
      return () => mine === ticket
    }
  }
}

export function useLatestFetch(): LatestFetch {
  const fetching = ref(false)
  const settled = ref(false)
  const loading = computed(() => !settled.value)
  const latest = useLatestTicket()

  async function run<T>(request: () => Promise<T>, apply: (result: T) => void): Promise<boolean> {
    const current = latest.begin()
    fetching.value = true
    try {
      const result = await request()
      if (!current()) return false
      apply(result)
      return true
    } finally {
      if (current()) {
        fetching.value = false
        settled.value = true
      }
    }
  }

  return { fetching, settled, loading, run }
}
