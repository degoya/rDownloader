import { fireEvent } from '@testing-library/vue'
import { describe, expect, it } from 'vitest'

import common from '@/locales/en/common.json'
import downloads from '@/locales/en/downloads.json'
import { mountComponent } from '@/test/mount'

import PackageDeleteModal from './PackageDeleteModal.vue'

/** The modal with its title, description, body and footer; everything else is the shared stub. */
const UModal = {
  props: ['title', 'description'],
  template: '<div><h2>{{ title }}</h2><p>{{ description }}</p><slot name="body" /><slot name="footer" /></div>'
}

const TITLE = downloads.confirm.delete_packages_title

function mount(several = true) {
  return mountComponent(PackageDeleteModal, {
    messages: { downloads },
    props: { title: TITLE, description: 'Remove 2 packages from the download list?', several },
    stubs: { UModal }
  })
}

function confirmButton(getAllByText: (text: string) => HTMLElement[]): HTMLElement {
  // The title is the heading and the confirm button's label; the button is the last.
  const matches = getAllByText(TITLE)
  return matches[matches.length - 1] as HTMLElement
}

/** Deleting packages keeps the finished files unless the box is ticked (RD-1530-02). */
describe('PackageDeleteModal', () => {
  it('keeps the finished files unless the box is ticked', async () => {
    const { emitted, getByLabelText, getAllByText } = mount()
    const box = getByLabelText(downloads.confirm.delete_package_files) as HTMLInputElement
    expect(box.checked).toBe(false)

    await fireEvent.click(confirmButton(getAllByText))
    await fireEvent.click(box)
    await fireEvent.click(confirmButton(getAllByText))

    expect(emitted('close')).toEqual([
      [{ confirmed: true, deleteFiles: false }],
      [{ confirmed: true, deleteFiles: true }]
    ])
  })

  it('says under the box what goes and that extracted contents stay', () => {
    // The shared stub hands the checkbox's description on as an attribute of the box.
    const hint = (several: boolean) => mount(several).getAllByLabelText(downloads.confirm.delete_package_files).at(-1)?.getAttribute('description')
    expect(hint(true)).toBe(downloads.confirm.delete_packages_files_hint)
    expect(hint(false)).toBe(downloads.confirm.delete_package_files_hint)
    expect(downloads.confirm.delete_package_files_hint).toContain('Extracted contents stay')
  })

  it('confirms nothing when cancelled, whatever the box says', async () => {
    const { emitted, getByLabelText, getByText } = mount()
    await fireEvent.click(getByLabelText(downloads.confirm.delete_package_files))
    await fireEvent.click(getByText(common.actions.cancel))
    expect(emitted('close')).toEqual([[{ confirmed: false, deleteFiles: false }]])
  })
})
