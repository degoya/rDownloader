// @vitest-environment node
/**
 * Every secret field says what it is for (RD-1640-03).
 *
 * A browser fills a password field by what the field says of itself, and one that says nothing is
 * filled with the sign-in password. `SecretField.vue` carries the right answer for each purpose;
 * this test holds the templates to it: no password field beside the component, no field whose name
 * says it holds a secret without it, a purpose on each, and the two sign-in purposes only where
 * the sign-in password is really asked for. The two pages outside the interface that have a
 * token field are plain HTML and are held to the same attributes.
 *
 * **What it does not see.** It reads the tags of a template. A field built in a render function,
 * and a secret in a field whose model has an innocent name, are for the review.
 */
import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..')
const COMPONENT = 'web/src/components/SecretField.vue'
const PAGES = ['extension/src/options.html', 'extension/src/popup.html', 'extension/src/send-file.html', 'crates/rd-capture/assets/link.html']

/** Where the rDownloader sign-in password is asked for, by file and model. Nothing else is one. */
const SIGN_IN: Record<string, string[]> = {
  'web/src/components/AuthGate.vue': ['password', 'confirmation'],
  'web/src/components/wizard/WizardPasswordStep.vue': ['password', 'confirmation'],
  // A backup without a sign-in password: the first one is set here.
  'web/src/components/wizard/WizardRestore.vue': ['newPassword', 'confirmation'],
  'web/src/components/settings/FullRestoreDialog.vue': ['password'],
  'web/src/components/settings/NewAccessConfirmation.vue': ['password'],
  'web/src/components/settings/SettingsBackupRestore.vue': ['importPassword'],
  'web/src/components/settings/SettingsMfaCard.vue': ['password'],
  'web/src/components/settings/SettingsOidcCard.vue': ['password'],
  'web/src/components/settings/SettingsPasskeysCard.vue': ['password'],
  'web/src/components/settings/SettingsPasswordCard.vue': ['currentPassword', 'newPassword', 'confirmPassword']
}

/** Fields with a secret's name whose value is meant to be seen. */
const VISIBLE: Record<string, string[]> = {
  // An archive password is public and shown wherever the package is (RD-104-04).
  'web/src/components/CollectorIntakeModal.vue': ['password'],
  'web/src/components/PackageEditModal.vue': ['password'],
  // The path of the password list, not a password.
  'web/src/components/SettingsPostprocessCard.vue': ['settings.passwords_file']
}

const PURPOSE = /^(?:sign-in|new-sign-in|foreign)$/
const SECRET_NAME = /passw|passphrase|secret|token|api_?key|cookies$|private_?key|certificate_pem|credential$/i
/** What an `autocomplete` outside the component would invite the browser to fill. */
const SIGN_IN_VALUE = /username|current-password|new-password/
const IGNORE_MARKS = ['data-1p-ignore', 'data-bwignore', 'data-form-type', 'data-lpignore']

type Attributes = Record<string, string>

/** The opening tags of `source` with their attributes, comments left out. */
function tags(source: string): { name: string, attributes: Attributes }[] {
  const markup = source.replace(/<!--[\s\S]*?-->/g, '').replace(/<(script|style)\b[\s\S]*?<\/\1>/g, '')
  return [...markup.matchAll(/<([A-Za-z][\w-]*)((?:\s+[^\s=>"'/]+(?:\s*=\s*(?:"[^"]*"|'[^']*'))?)*)\s*\/?>/g)].map(([, name, written]) => ({
    name: name!,
    attributes: Object.fromEntries([...written!.matchAll(/([^\s=>"'/]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'))?/g)]
      .map(([, key, double, single]) => [key!, double ?? single ?? '']))
  }))
}

/** `key` as written or bound, the shorthand included. */
function written(attributes: Attributes, key: string): string | undefined {
  return attributes[key] ?? attributes[`:${key}`] ?? attributes[`v-bind:${key}`]
}

/** The purposes a `purpose` can take: the literal, or both sides of a choice; null for anything else. */
function purposes(attributes: Attributes): string[] | null {
  const found = attributes.purpose !== undefined
    ? [attributes.purpose]
    : [...(attributes[':purpose'] ?? '').matchAll(/'([^']*)'/g)].map(match => match[1]!)
  return found.length > 0 && found.every(purpose => PURPOSE.test(purpose)) ? found : null
}

/** The model a field writes to, however it is bound. */
function modelOf(attributes: Attributes): string {
  return attributes['v-model'] ?? attributes['v-model.trim'] ?? attributes[':model-value'] ?? ''
}

/** What is wrong with the secret fields of one component. */
function componentFaults(path: string, source: string): string[] {
  const faults: string[] = []
  for (const { name, attributes } of tags(source)) {
    const model = modelOf(attributes)
    const at = `${path}: <${name}${model ? ` ${model}` : ''}>`
    if (name === 'SecretField') {
      const found = purposes(attributes)
      if (found === null) faults.push(`${at} names no purpose`)
      for (const own of ['type', 'autocomplete']) {
        if (written(attributes, own) !== undefined) faults.push(`${at} sets ${own}, which is the component's`)
      }
      const asksSignIn = SIGN_IN[path]?.includes(model) ?? false
      if (found?.some(purpose => (purpose !== 'foreign') !== asksSignIn)) {
        faults.push(`${at} ${asksSignIn ? 'asks for the sign-in password as a foreign secret' : 'is filled with the sign-in password'}`)
      }
      continue
    }
    if (/password/.test(written(attributes, 'type') ?? '')) faults.push(`${at} is a password field; use SecretField`)
    else if (/^(?:UInput|UTextarea|input|textarea)$/.test(name) && SECRET_NAME.test(model) && !VISIBLE[path]?.includes(model)) {
      faults.push(`${at} holds a secret; use SecretField`)
    }
    if (SIGN_IN_VALUE.test(written(attributes, 'autocomplete') ?? '')) faults.push(`${at} invites the browser to fill the sign-in`)
  }
  return faults
}

/** What is wrong with the password fields of a plain page; none of them asks for the sign-in password. */
function pageFaults(path: string, source: string): string[] {
  return tags(source).filter(tag => tag.name === 'input' && tag.attributes.type === 'password').flatMap(({ attributes }) => [
    ...(attributes.autocomplete === 'new-password' ? [] : [`${path}: #${attributes.id} needs autocomplete="new-password"`]),
    ...IGNORE_MARKS.filter(mark => !(mark in attributes)).map(mark => `${path}: #${attributes.id} lacks ${mark}`)
  ])
}

function components(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = join(directory, entry.name)
    return entry.isDirectory() ? components(path) : entry.name.endsWith('.vue') ? [relative(repoRoot, path).split('\\').join('/')] : []
  })
}

const read = (path: string) => readFileSync(join(repoRoot, path), 'utf8')
const all = components(join(repoRoot, 'web', 'src')).filter(path => path !== COMPONENT)

describe('the secret fields', () => {
  it('of the interface go through SecretField with a fitting purpose', () => {
    expect(all.flatMap(path => componentFaults(path, read(path)))).toEqual([])
  })

  it('of the pages outside the interface ask for nothing to be filled', () => {
    expect(PAGES.flatMap(path => pageFaults(path, read(path)))).toEqual([])
    // Both pages with a token field are still read as having one.
    expect(PAGES.filter(path => tags(read(path)).some(tag => tag.attributes.type === 'password'))).toEqual([PAGES[0], PAGES[3]])
  })

  it('has no exception left over', () => {
    for (const [path, models] of Object.entries({ ...SIGN_IN, ...VISIBLE })) {
      const present = tags(read(path)).map(tag => modelOf(tag.attributes))
      expect(models.filter(model => !present.includes(model)), path).toEqual([])
    }
  })
})

describe('the guard itself', () => {
  const NEW = 'web/src/components/New.vue'
  const faults = (markup: string, path = NEW) => componentFaults(path, `<template>${markup}</template>`)

  it.each([
    ['a password field of its own', '<UInput v-model="x" type="password" />', 'is a password field'],
    ['a password field switched by a binding', '<UInput v-model="x" :type="shown ? \'text\' : \'password\'" />', 'is a password field'],
    ['a plain password input', '<input type="password">', 'is a password field'],
    ['a secret in a plain field', '<UInput v-model="form.api_key" />', 'holds a secret'],
    ['a secret in a text area', '<UTextarea v-model="form.cookies" :rows="4" />', 'holds a secret'],
    ['no purpose', '<SecretField v-model="form.secret" />', 'names no purpose'],
    ['an unknown purpose', '<SecretField v-model="form.secret" purpose="other" />', 'names no purpose'],
    ['a purpose from a variable', '<SecretField v-model="form.secret" :purpose="purpose" />', 'names no purpose'],
    ['a foreign secret filled as the sign-in', '<SecretField v-model="form.secret" purpose="sign-in" />', 'is filled with the sign-in password'],
    ['a foreign secret stored as a new sign-in', '<SecretField v-model="form.secret" purpose="new-sign-in" />', 'is filled with the sign-in password'],
    ['an autocomplete beside the purpose', '<SecretField v-model="form.secret" purpose="foreign" autocomplete="off" />', 'sets autocomplete'],
    ['a foreign user name', '<UInput v-model="form.username" autocomplete="username" />', 'invites the browser']
  ])('refuses %s', (_, markup, expected) => {
    const found = faults(markup)
    expect(found).toHaveLength(1)
    expect(found[0]).toContain(expected)
  })

  it('refuses the sign-in password asked for as a foreign secret', () => {
    expect(faults('<SecretField v-model="password" purpose="foreign" />', 'web/src/components/settings/SettingsMfaCard.vue')[0])
      .toContain('asks for the sign-in password as a foreign secret')
  })

  it('reads a tag over several lines and an arrow function in an attribute', () => {
    expect(faults('<UInput\n  :rule="v => v > 1"\n  v-model="x"\n  type="password"\n/>')).toHaveLength(1)
  })

  it('accepts what fits', () => {
    expect(faults('<SecretField v-model="form.secret" purpose="foreign" /><UInput v-model="form.name" /><!-- <input type="password"> -->')).toEqual([])
    expect(faults('<SecretField v-model="password" :purpose="first ? \'new-sign-in\' : \'sign-in\'" />', 'web/src/components/AuthGate.vue')).toEqual([])
  })

  it('refuses a page whose token field says too little', () => {
    const marks = IGNORE_MARKS.map(mark => `${mark}="other"`).join(' ')
    expect(pageFaults('page.html', `<input id="token" type="password" autocomplete="off" ${marks}>`)).toHaveLength(1)
    expect(pageFaults('page.html', '<input id="token" type="password" autocomplete="new-password">')).toHaveLength(IGNORE_MARKS.length)
    expect(pageFaults('page.html', `<input id="token" type="password" autocomplete="new-password" ${marks}>`)).toEqual([])
  })
})
