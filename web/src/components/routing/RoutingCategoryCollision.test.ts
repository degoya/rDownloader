/**
 * The collision rule of a category (RD-1620-16): it has an endpoint of its own, called after the
 * category was saved, when the form is empty again. It was read there, so a chosen rule was never
 * sent and every later save took a stored one away.
 */
import { fireEvent, screen, waitFor, within } from '@testing-library/vue'
import { defineComponent, h } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, confirmMock, eventStreamMock } from '@/test/mocks'

import type { CollisionPolicy } from '@/api/storage'
import type { Category, StorageRoot } from '@/api/types'
import common from '@/locales/en/common.json'
import routing from '@/locales/en/routing.json'
import { mountComponent } from '@/test/mount'

const get = vi.fn()
const post = vi.fn()
const put = vi.fn()
vi.mock('@/api/client', () => apiClientMock({
  GET: (...args: unknown[]) => get(...args),
  POST: (...args: unknown[]) => post(...args),
  PUT: (...args: unknown[]) => put(...args),
  responseError: vi.fn(() => 'rejected')
}))
const listPolicies = vi.fn()
const setPolicy = vi.fn()
vi.mock('@/api/storage', async original => ({
  ...await original<typeof import('@/api/storage')>(),
  listCollisionPolicies: () => listPolicies(),
  setCategoryCollisionPolicy: (id: string, policy: CollisionPolicy | null) => setPolicy(id, policy)
}))
vi.mock('@/composables/useConfirm', () => confirmMock())
vi.mock('@/composables/useEventStream', () => eventStreamMock())

const { default: RoutingCategories } = await import('./RoutingCategories.vue')

const ROOT: StorageRoot = {
  id: 'root-1',
  name: 'Downloads',
  path: '/downloads',
  is_default: true,
  minimum_free_bytes: null,
  persistence: 'persistent'
}

/** The select reduced to its value: a click picks `overwrite`, a double click inherits. */
const CollisionStub = defineComponent({
  props: { modelValue: { type: String, default: null } },
  emits: ['update:modelValue'],
  setup: (props, { emit }) => () => h('button', {
    'type': 'button',
    'data-testid': 'collision',
    'onClick': () => emit('update:modelValue', 'overwrite'),
    'onDblclick': () => emit('update:modelValue', null)
  }, props.modelValue ?? 'inherit')
})

function category(id: string, name: string, extra: Partial<Category> = {}): Category {
  return {
    id,
    name,
    color: '#38BDF8',
    storage_root_id: ROOT.id,
    relative_path: name.toLowerCase(),
    is_default: false,
    selectable: true,
    ...extra
  } as Category
}

function mount(categories: Category[]) {
  return mountComponent(RoutingCategories, {
    messages: { routing },
    props: { modelValue: categories, roots: [ROOT], loading: false, loadError: null },
    stubs: { UInputTags: true, CollisionPolicySelect: CollisionStub }
  })
}

/** The server's rules, answered to every read of the list. */
let stored: { id: string, policy: CollisionPolicy }[] = []

function collisionSelect(): HTMLElement {
  return screen.getByTestId('collision')
}

async function open(name: string): Promise<void> {
  const row = screen.getByText(name).closest('div.border') as HTMLElement
  await fireEvent.click(within(row).getByRole('button', { name: common.actions.edit }))
}

async function save(): Promise<void> {
  await fireEvent.click(screen.getByRole('button', { name: common.actions.save }))
  await screen.findByText(routing.category.updated)
}

describe('RoutingCategories collision rule', () => {
  beforeEach(() => {
    stored = []
    get.mockReset()
    get.mockImplementation(async (path: string) => {
      if (path === '/api/v1/postprocess/scripts') return { data: { scripts: [], directory: '/scripts' } }
      return { data: [] }
    })
    post.mockReset()
    put.mockReset()
    put.mockResolvedValue({ data: category('cat-1', 'Films') })
    listPolicies.mockReset()
    listPolicies.mockImplementation(async () => ({ ok: true, data: { categories: stored } }))
    setPolicy.mockReset()
    setPolicy.mockResolvedValue({ ok: true, data: { message: 'saved' } })
  })

  it('sends the rule chosen for a category', async () => {
    mount([category('cat-1', 'Films')])
    await open('Films')
    await fireEvent.click(collisionSelect())
    await save()
    expect(setPolicy.mock.calls).toEqual([['cat-1', 'overwrite']])
  })

  it('sends the rule chosen for a new category under the id it got', async () => {
    post.mockResolvedValue({ data: category('cat-9', 'Series') })
    mount([category('cat-1', 'Films')])
    await fireEvent.update(screen.getByPlaceholderText(routing.category.name_placeholder), 'Series')
    await fireEvent.click(collisionSelect())
    await fireEvent.click(screen.getByRole('button', { name: routing.category.create }))
    await waitFor(() => expect(setPolicy.mock.calls).toEqual([['cat-9', 'overwrite']]))
  })

  it('leaves a stored rule alone when something else is saved', async () => {
    stored = [{ id: 'cat-1', policy: 'skip' }]
    mount([category('cat-1', 'Films')])
    await waitFor(() => expect(screen.getByTestId('category-collision-badge')).toBeTruthy())
    await open('Films')
    expect(collisionSelect().textContent).toBe('skip')
    await save()
    expect(setPolicy.mock.calls).toEqual([])
  })

  it('takes a stored rule away when inheriting is chosen', async () => {
    stored = [{ id: 'cat-1', policy: 'skip' }]
    mount([category('cat-1', 'Films')])
    await waitFor(() => expect(screen.getByTestId('category-collision-badge')).toBeTruthy())
    await open('Films')
    await fireEvent.dblClick(collisionSelect())
    await save()
    expect(setPolicy.mock.calls).toEqual([['cat-1', null]])
  })
})
