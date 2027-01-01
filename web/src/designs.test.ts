/**
 * The designs' colours (RD-1750-01): one file, `assets/designs.json`, from which the sheet is
 * generated. This holds the sheet to the file, the file to the names of `themes.ts`, and what the
 * page is painted with to what the file says, for the designs that hand over greys as well.
 */
import { spawnSync } from 'node:child_process'
import { readFileSync } from 'node:fs'

import { afterAll, beforeAll, describe, expect, it } from 'vitest'

import designs from '@/assets/designs.json'
import { contrast, loadRules, over, resolveColour, type Colour } from '@/test/renderedColors'
import { brightnessOf, FAMILIES, familyOf, settingOf, THEME_SETTINGS, themeOf, THEMES, type ThemeName } from '@/themes'

const STORED: Record<string, ThemeName> = { 'midnight-dark': 'midnight', 'oled-dark': 'oled', 'sand-light': 'sand', 'high-contrast-dark': 'contrast', 'high-contrast-light': 'contrast-light' }
const nameOf = (id: string) => STORED[id] ?? id as ThemeName
const root = document.documentElement
let rules: Awaited<ReturnType<typeof loadRules>>

const toGamma = (value: number) => value <= 0.0031308 ? value * 12.92 : 1.055 * value ** (1 / 2.4) - 0.055
const hex = (color: Colour) => '#' + color.channels.map(value => Math.round(toGamma(value) * 255).toString(16).padStart(2, '0')).join('')

beforeAll(async () => {
  rules = await loadRules()
})

afterAll(() => {
  root.className = ''
  delete root.dataset.theme
  delete root.dataset.palette
})

it('designs.css is what designs.json gives', () => {
  const { status, stderr } = spawnSync(process.execPath, ['scripts/designs-css.mjs', '--check'], { encoding: 'utf8' })
  expect(stderr).toBe('')
  expect(status).toBe(0)
})

it('the file and the names of the interface are the same list', () => {
  expect(new Set(designs.designs.map(design => nameOf(design.id)))).toEqual(new Set(Object.keys(THEMES).filter(name => name !== 'light' && name !== 'dark')))
  // Every family has its light and its dark side.
  expect(designs.designs.map(design => design.family).filter((family, at, all) => all.indexOf(family) !== at)).toHaveLength(FAMILIES.length - 1)
  expect(designs.designs).toHaveLength(2 * (FAMILIES.length - 1))
  for (const design of designs.designs) {
    expect(design.id).toBe(`${design.family}-${design.dark ? 'dark' : 'light'}`)
    expect(THEMES[nameOf(design.id)].base, design.id).toBe(design.dark ? 'dark' : 'light')
    expect(Object.values(design.colors).every(color => /^#[\da-f]{6}$/.test(color)), design.id).toBe(true)
  }
})

it('NOTICE names every source and its copyright', () => {
  const notice = readFileSync('../NOTICE', 'utf8')
  for (const source of Object.values(designs.sources)) {
    expect(notice).toContain(source.url)
    expect(notice).toContain(source.copyright)
  }
  expect(designs.designs.flatMap(design => 'source' in design ? [design.source] : [])).toEqual(Object.keys(designs.sources).flatMap(key => [key, key]))
})

describe.each(designs.designs)('$id', ({ id, dark, colors }) => {
  // The shared file calls the stronger of the two hairlines the border.
  const TOKENS = {
    'background': 'bg', 'surface': 'bg-elevated', 'text': 'text', 'text-muted': 'text-muted', 'border': 'border-muted',
    'accent-text': 'primary', 'success': 'success', 'warning': 'warning', 'danger': 'error', 'info': 'info'
  } as const

  it('is painted in the colours of the file', () => {
    root.className = dark ? 'dark' : 'light'
    root.dataset.theme = nameOf(id)
    root.dataset.palette = 'design'
    for (const [field, token] of Object.entries(TOKENS)) {
      expect(hex(resolveColour(rules, `var(--ui-${token})`)), field).toBe(colors[field as keyof typeof TOKENS])
    }
  })

  it('keeps its text readable on what is selected and on the ground above a card', () => {
    const color = (value: string) => resolveColour(rules, value)
    expect(contrast(color(colors.text), color(colors.selection))).toBeGreaterThanOrEqual(4.5)
    root.className = dark ? 'dark' : 'light'
    root.dataset.theme = nameOf(id)
    expect(contrast(color('var(--ui-text)'), color('var(--ui-bg-accented)'))).toBeGreaterThanOrEqual(4.5)
  })
})

it('an accent of ours stays a shade of its own scale on every design', () => {
  const sheet = readFileSync('src/assets/designs.css', 'utf8')
  const chosen = [...sheet.matchAll(/((?::root[^{]*\[data-palette="(?!design)\w+"\][,\s]*)+)\{\s*--ui-primary: ([^;]+);/g)]
  expect(chosen.length).toBeGreaterThan(0)
  for (const [, , value] of chosen) expect(value).toMatch(/^var\(--ui-color-primary-(100|200|300|900|950)\)$/)
})

it('a shade is lightened only where the usual one cannot be read', () => {
  // Ocean's usual shade falls short on Nord's dark cards.
  root.className = 'dark'
  root.dataset.theme = 'nord-dark'
  root.dataset.palette = 'ocean'
  const surface = resolveColour(rules, 'var(--ui-bg-elevated)')
  const usual = resolveColour(rules, 'var(--ui-color-primary-400)')
  const used = resolveColour(rules, 'var(--ui-primary)')
  const onTint = (color: Colour) => contrast(color, over(color, 0.1, surface))
  expect(onTint(usual)).toBeLessThan(4.5)
  expect(onTint(used)).toBeGreaterThanOrEqual(4.5)
})

describe('a stored name', () => {
  it('of a family that had one side stays that side, and the family has the other two as well', () => {
    for (const [name, base] of [['midnight', 'dark'], ['oled', 'dark'], ['sand', 'light'], ['contrast', 'dark']] as const) {
      expect([themeOf(name, 'light'), themeOf(name, 'dark'), brightnessOf(name)]).toEqual([name, name, base])
      const other = base === 'dark' ? 'light' : 'dark'
      expect([settingOf(name, other), settingOf(name, 'system')]).toEqual([`${name}-${other}`, `${name}-system`])
    }
  })

  it.each(THEME_SETTINGS)('%s is a family and a brightness, and back', (setting) => {
    const family = familyOf(setting)
    expect(FAMILIES).toContain(family)
    expect(settingOf(family, brightnessOf(setting))).toBe(setting)
    const shown = themeOf(setting, 'dark')
    expect(THEMES[shown]).toBeDefined()
    if (brightnessOf(setting) === 'system') {
      expect([THEMES[themeOf(setting, 'light')].base, THEMES[shown].base]).toEqual(['light', 'dark'])
    }
  })
})
