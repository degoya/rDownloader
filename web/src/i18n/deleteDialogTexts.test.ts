import { describe, expect, it } from 'vitest'

import de from '@/locales/de/downloads.json'
import en from '@/locales/en/downloads.json'

/**
 * Removing packages or files from the download list keeps the finished files in the destination
 * folder (RD-1530-01). The dialogs for several packages and for selected files said "with all
 * files" and named only the deleted incomplete ones, which read as deleting from disk.
 */
const DIALOGS = [
  'delete_package_description',
  'delete_package_active',
  'delete_packages_description',
  'delete_packages_active',
  'remove_files_description'
] as const

const LANGUAGES = [
  { name: 'de', confirm: de.confirm, kept: 'fertige Dateien bleiben im Zielordner erhalten', misleading: /mit allen Dateien/u },
  { name: 'en', confirm: en.confirm, kept: 'finished files stay in the destination folder', misleading: /with all (its|their) files/u }
]

describe('delete and remove dialogs of the download list', () => {
  for (const { name, confirm, kept, misleading } of LANGUAGES) {
    it(`say in ${name} that finished files stay, in every plural form`, () => {
      for (const key of DIALOGS) {
        const forms = confirm[key].split(' | ')
        expect(forms.length, key).toBeGreaterThan(0)
        for (const form of forms) {
          expect(form, `${name} ${key}`).toContain(kept)
          expect(form, `${name} ${key}`).not.toMatch(misleading)
        }
      }
    })
  }
})
