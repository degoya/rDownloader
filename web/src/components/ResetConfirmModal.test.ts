/** RD-1650-24: the reset dialog says what the collision rule does with the finished file. */
import { screen } from '@testing-library/vue'
import { describe, expect, it } from 'vitest'

import { COLLISION_POLICIES, type CollisionPolicy } from '@/api/storage'
import de from '@/locales/de/downloads.json'
import en from '@/locales/en/downloads.json'
import es from '@/locales/es/downloads.json'
import fr from '@/locales/fr/downloads.json'
import { mountComponent } from '@/test/mount'

import ResetConfirmModal from './ResetConfirmModal.vue'

const UModal = { template: '<div><slot name="body" /><slot name="footer" /></div>' }
const UCheckbox = { props: ['description'], template: '<p data-testid="hint">{{ description }}</p>' }

function hint(policy: CollisionPolicy | null, downloads: object = en, locale = 'en'): string {
  const view = mountComponent(ResetConfirmModal, {
    messages: { downloads },
    locale,
    props: { files: ['a.bin'], hasCompleted: true, policy },
    stubs: { UModal, UCheckbox }
  })
  const text = screen.getByTestId('hint').textContent ?? ''
  view.unmount()
  return text
}

describe('ResetConfirmModal', () => {
  it('says what happens to the finished file under each rule', () => {
    expect(hint('rename')).toContain('the new one lands beside it')
    expect(hint('overwrite')).toContain('replaces the finished one')
    expect(hint('overwrite')).not.toContain('beside')
    expect(hint('skip')).toContain('no new one is written')
    expect(hint('compare')).toContain('only if its contents differ')
    expect(hint('ask')).toContain('waits until you decide')
  })

  it('leaves it to each package when several rules may apply', () => {
    expect(hint(null)).toContain('each package\'s collision rule decides: “Rename”')
  })

  it.each([['de', de], ['es', es], ['fr', fr], ['en', en]] as const)('has its own sentence for every rule in %s', (locale, catalogue) => {
    const texts = COLLISION_POLICIES.map(policy => hint(policy, catalogue, locale))
    COLLISION_POLICIES.forEach((policy, index) => expect(texts[index]).toContain(catalogue.collision.policies[policy]))
    expect(new Set(texts).size).toBe(COLLISION_POLICIES.length)
  })
})
