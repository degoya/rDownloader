import { ref, watch, type Ref } from 'vue'

/**
 * A value chosen for the ticked rows, shown only while exactly those rows are ticked (RD-1650-14).
 *
 * A choice applies at once, so a row ticked afterwards did not get it, and the field is `empty`
 * again rather than claiming it did. A list that is read again hands over a new
 * array of the same keys, in any order, and changes nothing.
 */
export function useSelectionChoice<T>(selectedKeys: Readonly<Ref<string[]>>, empty: T) {
  const shown = ref(empty) as Ref<T>
  let chosenFor: Set<string> | null = null

  function choose(value: T): void {
    shown.value = value
    chosenFor = new Set(selectedKeys.value)
  }

  watch(selectedKeys, (keys) => {
    if (!chosenFor) return
    if (keys.length === chosenFor.size && keys.every(key => chosenFor?.has(key))) return
    chosenFor = null
    shown.value = empty
  })

  return { shown, choose }
}
