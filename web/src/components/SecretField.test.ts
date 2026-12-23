/** What a secret field tells the browser and the password manager about itself (RD-1640-03). */
import { fireEvent } from '@testing-library/vue'
import { describe, expect, it, vi } from 'vitest'

import SecretField from '@/components/SecretField.vue'
import { modelInput, mountComponent } from '@/test/mount'

const IGNORE_MARKS = ['data-1p-ignore', 'data-bwignore', 'data-form-type', 'data-lpignore']

/** The shared stub draws both controls as an `<input>`; here it matters which one it is. */
const UTextarea = { ...modelInput, template: modelInput.template.replace('<input', '<textarea') }

function field(props: Record<string, unknown>): HTMLElement {
  return mountComponent(SecretField, { props, stubs: { UTextarea } }).container.querySelector('input, textarea')!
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
