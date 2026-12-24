/** What a secret field tells the browser and the password manager about itself (RD-1640-03). */
import { fireEvent, screen } from '@testing-library/vue'
import { describe, expect, it, vi } from 'vitest'

import SecretField from '@/components/SecretField.vue'
import common from '@/locales/en/common.json'
import { modelInput, mountComponent } from '@/test/mount'

const IGNORE_MARKS = ['data-1p-ignore', 'data-bwignore', 'data-form-type', 'data-lpignore']

/** The shared stub draws both controls as an `<input>`; here it matters which one it is. */
const UTextarea = { ...modelInput, template: modelInput.template.replace('<input', '<textarea') }

function field(props: Record<string, unknown>): HTMLElement {
  return mountComponent(SecretField, { props, stubs: { UTextarea } }).container.querySelector('input:not([hidden]), textarea')!
}

/** The name a foreign secret is stored under, the field no person sees. */
function storedAs(props: Record<string, unknown>): HTMLInputElement | null {
  return mountComponent(SecretField, { props, stubs: { UTextarea } }).container.querySelector('input[hidden]')
}

describe('SecretField', () => {
  it.each([['sign-in', 'current-password'], ['new-sign-in', 'new-password']])('leaves %s to the password manager as %s', (purpose, expected) => {
    const input = field({ purpose })
    expect(input.getAttribute('type')).toBe('password')
    expect(input.getAttribute('autocomplete')).toBe(expected)
    for (const mark of IGNORE_MARKS) expect(input.hasAttribute(mark)).toBe(false)
  })

  it.each([false, true])('asks for nothing to be filled into a foreign secret (multiline: %s)', (multiline) => {
    const input = field({ purpose: 'foreign', multiline })
    expect(input.tagName).toBe(multiline ? 'TEXTAREA' : 'INPUT')
    expect(input.getAttribute('autocomplete')).toBe('new-password')
    for (const mark of IGNORE_MARKS) expect(input.hasAttribute(mark)).toBe(true)
  })

  // A browser offers to store what was typed, and without a user name every value of one address is
  // the same entry: the sign-in password was replaced (RD-1650-01).
  it('gives a foreign secret a user name of its own, before the field and unseen', () => {
    const name = storedAs({ purpose: 'foreign' })!
    expect(name.type).toBe('text')
    expect(name.getAttribute('autocomplete')).toBe('username')
    expect(name.value).toBe(common.forms.other_secret)
    expect(name.readOnly).toBe(true)
    for (const mark of IGNORE_MARKS) expect(name.hasAttribute(mark)).toBe(true)
    expect(name.compareDocumentPosition(name.parentElement!.querySelector('input[type="password"]')!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    // One text box for a screen reader and the keyboard, not two.
    expect(screen.queryAllByRole('textbox')).toEqual([])
  })

  it.each([
    ['the sign-in', { purpose: 'sign-in' }],
    ['a new sign-in password', { purpose: 'new-sign-in' }],
    ['a readable secret of several lines', { purpose: 'foreign', multiline: true }]
  ])('gives %s no user name', (_, props) => {
    expect(storedAs(props)).toBeNull()
  })

  it('passes on what the caller writes, but not another type or autocomplete', () => {
    const input = field({ 'purpose': 'foreign', 'data-testid': 'key', 'placeholder': 'Key', 'type': 'text', 'autocomplete': 'off' })
    expect(input.dataset.testid).toBe('key')
    expect(input.getAttribute('placeholder')).toBe('Key')
    expect(input.getAttribute('type')).toBe('password')
    expect(input.getAttribute('autocomplete')).toBe('new-password')
  })

  it('hands the typed value to its model', async () => {
    const update = vi.fn()
    await fireEvent.update(field({ 'purpose': 'foreign', 'modelValue': '', 'onUpdate:modelValue': update }), 'typed')
    expect(update).toHaveBeenCalledWith('typed')
  })
})
