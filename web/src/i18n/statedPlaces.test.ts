/**
 * RD-1650-24: sentences that name a control quote its real label, in every required language: the
 * assistant's button on the status card, the plugin page's tab, the update switch, the pushed
 * rule, the commands that lead back in, and one wording for clearing the failed packages.
 */
import { readFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

import { REQUIRED_LOCALES } from '@/i18n/languages'

const locales = resolve(dirname(fileURLToPath(import.meta.url)), '../locales')

function text(locale: string, domain: string, ...path: string[]): string {
  const tree = JSON.parse(readFileSync(join(locales, locale, `${domain}.json`), 'utf8')) as unknown
  return path.reduce((node, key) => (node as Record<string, unknown>)[key], tree) as string
}

describe.each([...REQUIRED_LOCALES])('stated places in %s', locale => {
  const of = (domain: string, ...path: string[]): string => text(locale, domain, ...path)

  it('names the plugin page by its tabs and switches', () => {
    const catalogue = of('plugins', 'tabs', 'catalogue')
    expect(of('plugins', 'installed', 'empty')).toContain(catalogue)
    expect(of('plugins', 'versions', 'auto_update_global_hint')).toContain(catalogue)
    expect(of('plugins', 'versions', 'auto_update_global_hint')).toContain(of('plugins', 'updates', 'automatic_all'))
  })

  it('uses one wording for clearing the failed packages', () => {
    const label = of('downloads', 'header', 'clear_failed')
    expect(of('settings', 'clear_failed_delete_files', 'label')).toBe(label)
    expect(of('settings', 'clear_failed_delete_files', 'description')).toContain(label)
  })

  it('names the ways back in and the rule that pushes', () => {
    expect(of('system', 'password', 'description')).toContain('rdownloader auth reset-password')
    expect(of('system', 'mfa', 'description')).toContain('rdownloader auth reset-password --disable-totp')
    expect(of('settings', 'web_push', 'events_description')).toContain('Browser push')
    expect(of('settings', 'web_push', 'events_description')).toContain('{events}')
  })

  it('names job and account, and the assistant button, by parameter', () => {
    for (const name of ['{job}', '{account}']) expect(of('remote_jobs', 'discard', 'confirm_description')).toContain(name)
    expect(of('system', 'readiness', 'checks', 'wizard', 'missing')).toContain('{button}')
  })
})
