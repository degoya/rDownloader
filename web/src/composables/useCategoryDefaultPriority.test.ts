/**
 * The category editor's default priority (RD-1590-04): read from the category, sent on its own
 * route only when it changed, and put on the category's row.
 */
import { defineComponent, ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { Category } from '@/api/types'
import common from '@/locales/en/common.json'
import routing from '@/locales/en/routing.json'
import { mountComponent } from '@/test/mount'

import { useCategoryDefaultPriority } from './useCategoryDefaultPriority'

const put = vi.hoisted(() => vi.fn())
vi.mock('@/api/categoryImport', () => ({ setCategoryDefaultPriority: put }))

function host() {
  let editor: ReturnType<typeof useCategoryDefaultPriority> | null = null
  mountComponent(defineComponent({
    setup() {
      editor = useCategoryDefaultPriority()
      return () => null
    }
  }), { messages: { common, routing } })
  if (!editor) throw new Error('not mounted')
  return editor as ReturnType<typeof useCategoryDefaultPriority>
}

const CATEGORY = { id: 'c1', name: 'Series', default_priority: 'high' } as unknown as Category

describe('useCategoryDefaultPriority', () => {
  beforeEach(() => {
    put.mockReset().mockResolvedValue({ ok: true, data: { category_id: 'c1', default_priority: 'low' } })
  })

  it('offers none and the three priorities, and reads the stored one', () => {
    const editor = host()
    expect(editor.items.value.map(item => item.label)).toEqual([routing.category.default_priority_none, 'High', 'Normal', 'Low'])
    editor.fill(CATEGORY)
    expect(editor.selected.value).toBe('high')
  })

  it('sends nothing when it did not change', async () => {
    const editor = host()
    editor.fill(CATEGORY)
    const rows = ref<Category[]>([CATEGORY])
    expect(await editor.save('c1', editor.change(), rows)).toBeNull()
    expect(put).not.toHaveBeenCalled()
  })

  it('sends a change and puts it on the row', async () => {
    const editor = host()
    editor.fill(CATEGORY)
    editor.selected.value = 'low'
    const rows = ref<Category[]>([CATEGORY])
    expect(await editor.save('c1', editor.change(), rows)).toBeNull()
    expect(put).toHaveBeenCalledWith('c1', 'low')
    expect((rows.value[0] as Category & { default_priority: string }).default_priority).toBe('low')
  })

  it('removes it with null', async () => {
    const editor = host()
    editor.fill(CATEGORY)
    editor.reset()
    expect(editor.change()).toEqual({ wanted: null, before: null })
    editor.fill(CATEGORY)
    editor.selected.value = editor.items.value[0]!.value
    await editor.save('c1', editor.change(), ref<Category[]>([CATEGORY]))
    expect(put).toHaveBeenCalledWith('c1', null)
  })
})
