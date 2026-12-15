import { computed, ref, type Ref } from 'vue'
import { useI18n } from 'vue-i18n'

import type { Category, DownloadPriority } from '@/api/types'
import { setCategoryDefaultPriority, type CategoryWithPriority } from '@/api/categoryImport'
import { translateServerMessage } from '@/i18n/server'
import { INHERIT_LEVEL, priorityItems } from '@/utils/format'

/** What a save sends: the priority wanted, and the one the category had when it was opened. */
interface PriorityChange {
  wanted: DownloadPriority | null
  before: DownloadPriority | null
}

/**
 * The category editor's default priority (RD-1590-04): what a new package of the category gets
 * when it brings none of its own. Like the download window it rides a route of its own, so it is
 * read before the category is saved and sent afterwards, only when it changed.
 */
export function useCategoryDefaultPriority() {
  const { t } = useI18n()
  const selected = ref<string>(INHERIT_LEVEL)
  const stored = ref<DownloadPriority | null>(null)
  const items = computed(() => [
    { label: t('routing.category.default_priority_none'), value: INHERIT_LEVEL },
    ...priorityItems()
  ])

  function reset(): void {
    selected.value = INHERIT_LEVEL
    stored.value = null
  }

  function fill(category: Category): void {
    stored.value = (category as CategoryWithPriority).default_priority ?? null
    selected.value = stored.value ?? INHERIT_LEVEL
  }

  function change(): PriorityChange {
    const wanted = selected.value === INHERIT_LEVEL ? null : selected.value as DownloadPriority
    return { wanted, before: stored.value }
  }

  /** Sends the change to the category `id` and puts it on its row; answers a failure's message. */
  async function save(id: string, change: PriorityChange, categories: Ref<Category[]>): Promise<string | null> {
    if (change.wanted === change.before) return null
    const answer = await setCategoryDefaultPriority(id, change.wanted)
    if (!answer.ok) return translateServerMessage(answer.message)
    categories.value = categories.value.map(item => item.id === id
      ? { ...item, default_priority: answer.data.default_priority } as Category
      : item)
    return null
  }

  return { selected, items, reset, fill, change, save }
}
