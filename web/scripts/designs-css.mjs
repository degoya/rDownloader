/**
 * Writes `src/assets/designs.css` from `src/assets/designs.json` (RD-1750-01).
 *
 *   node scripts/designs-css.mjs            writes the sheet
 *   node scripts/designs-css.mjs --check    exits 1 when it is not what the values give
 *
 * A design with `neutral` hands Nuxt UI its greys and takes everything else as Light and Dark do. One
 * without sets Nuxt UI's tokens themselves; what its colours do not name is worked out here: the
 * ground above a card, the greys between the two of the text, a field's border, and the shade in
 * which each of our accents can be read on it. `src/assets/contrast.test.ts` measures the result.
 */
import { readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'

const at = path => new URL(`../src/${path}`, import.meta.url)
const TARGET = at('assets/designs.css')

/** The stored names of the designs whose bare name is one side of them (`src/themes.ts`). */
const STORED = { 'midnight-dark': 'midnight', 'oled-dark': 'oled', 'sand-light': 'sand', 'high-contrast-dark': 'contrast', 'high-contrast-light': 'contrast-light' }
/** Our accents and their scales, as `PALETTES` in `src/themes.ts`. */
const ACCENTS = { signal: 'signal', ocean: 'blue', violet: 'violet', forest: 'emerald', rose: 'rose', amber: 'amber' }
/** The shades an accent is taken in, the usual one first; Violet starts a step lighter in the dark. */
const SHADES = { dark: ['400', '300', '200', '100'], light: ['800', '900', '950'] }

const TEXT = 4.5
const FIELD = 3

const toLinear = value => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4
const toGamma = value => value <= 0.0031308 ? value * 12.92 : 1.055 * value ** (1 / 2.4) - 0.055
const channels = hex => [1, 3, 5].map(from => Number.parseInt(hex.slice(from, from + 2), 16))
const toHex = values => '#' + values.map(value => Math.round(value).toString(16).padStart(2, '0')).join('')
/** `share` of `over` laid on `ground`, as a browser composites it. */
const mix = (ground, over, share) => toHex(channels(ground).map((value, index) => value * (1 - share) + channels(over)[index] * share))

function contrast(left, right) {
  const [low, high] = [left, right]
    .map(hex => channels(hex).map(value => toLinear(value / 255)))
    .map(([red, green, blue]) => 0.2126 * red + 0.7152 * green + 0.0722 * blue)
    .sort((x, y) => x - y)
  return (high + 0.05) / (low + 0.05)
}

function fromOklch(text) {
  const [, lightness, chroma, hue] = /^oklch\(([\d.]+)% ([\d.]+) ([\d.]+|none)\)$/.exec(text)
  const angle = (Number(hue) || 0) * Math.PI / 180
  const a = Number(chroma) * Math.cos(angle)
  const b = Number(chroma) * Math.sin(angle)
  const l = (Number(lightness) / 100 + 0.3963377774 * a + 0.2158037573 * b) ** 3
  const m = (Number(lightness) / 100 - 0.1055613458 * a - 0.0638541728 * b) ** 3
  const s = (Number(lightness) / 100 - 0.0894841775 * a - 1.291485548 * b) ** 3
  return toHex([
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s
  ].map(value => toGamma(Math.min(1, Math.max(0, value))) * 255))
}

const sheets = [
  readFileSync(createRequire(import.meta.url).resolve('tailwindcss/theme.css'), 'utf8'),
  readFileSync(at('assets/main.css'), 'utf8')
].join('\n')

/** A shade of Tailwind's or of our own scales as `#rrggbb`. */
function shade(scale, step) {
  const value = new RegExp(`--color-${scale}-${step}:\\s*([^;]+);`).exec(sheets)?.[1].trim()
  if (value === undefined) throw new Error(`no shade ${scale}-${step}`)
  return value.startsWith('#') ? value : fromOklch(value)
}

/** The first candidate that passes; none is an error, so nothing unreadable is ever written. */
function first(candidates, passes, what) {
  const found = candidates.find(passes)
  if (found === undefined) throw new Error(`${what}: no value passes`)
  return found
}

const steps = (from, to, by) => Array.from({ length: Math.round(Math.abs(to - from) / Math.abs(by)) + 1 }, (_, index) => from + index * by)

const block = (selectors, declarations) =>
  `${selectors.join(',\n')} {\n${Object.entries(declarations).map(([name, value]) => `  --ui-${name}: ${value};`).join('\n')}\n}\n`

/** A design that hands over its greys. */
function neutralBlock(name, { dark, colors, neutral }) {
  const declarations = Object.fromEntries(Object.entries(neutral).map(([step, value]) => [`color-neutral-${step}`, value]))
  if (colors.background !== (dark ? neutral['900'] : '#ffffff')) declarations.bg = colors.background
  return block([`:root[data-theme="${name}"]`], declarations)
}

/** A design that sets the tokens. `:root:not(.dark)` in `main.css` is outranked by the extra class. */
function tokenBlocks(name, { id, dark, colors }) {
  const { background, surface, text, border } = colors
  const grounds = [background, surface]
  const strongest = dark ? '#ffffff' : '#000000'
  const readable = (color, limit = TEXT) => grounds.every(ground => contrast(color, ground) >= limit)
  const onItsTint = color => readable(color) && grounds.every(ground => contrast(color, mix(ground, color, 0.1)) >= TEXT)
  const highlighted = mix(text, strongest, 0.5)

  const root = `:root${dark ? '.dark' : ':not(.dark)'}[data-theme="${name}"]`
  const parts = [block([root], {
    'bg': background,
    'bg-muted': surface,
    'bg-elevated': surface,
    'bg-accented': first(steps(0.14, 0.02, -0.02).map(share => mix(surface, text, share)), color => contrast(text, color) >= TEXT, `${id}, the ground above a card`),
    'bg-inverted': highlighted,
    'text': text,
    'text-muted': colors['text-muted'],
    'text-toned': mix(colors['text-muted'], text, 0.5),
    'text-highlighted': highlighted,
    // An accent passes as text on the page, so the page's colour passes as the label on it.
    'text-inverted': dark ? background : '#ffffff',
    'border': border,
    'border-muted': border,
    'border-accented': first(steps(0.2, 1, 0.05).map(share => mix(background, text, share)), color => readable(color, FIELD), `${id}, a field's border`),
    'border-inverted': highlighted,
    'success': colors.success,
    'info': colors.info,
    'warning': colors.warning,
    'error': colors.danger
  }), block([`${root}[data-palette="design"]`], { primary: colors['accent-text'] })]

  const byShade = new Map()
  for (const [accent, scale] of Object.entries(ACCENTS)) {
    const from = dark && accent === 'violet' ? 1 : 0
    const candidates = SHADES[dark ? 'dark' : 'light'].slice(from)
    const step = first(candidates, candidate => onItsTint(shade(scale, candidate)), `${id}, accent ${accent}`)
    if (step !== candidates[0]) byShade.set(step, [...byShade.get(step) ?? [], `${root}[data-palette="${accent}"]`])
  }
  for (const [step, selectors] of byShade) parts.push(block(selectors, { primary: `var(--ui-color-primary-${step})` }))
  return parts.join('\n')
}

const { designs } = JSON.parse(readFileSync(at('assets/designs.json'), 'utf8'))
const sheet = [
  '/*\n * Generated from designs.json by `pnpm run generate:designs`; not edited by hand. Where the colours\n * come from: `sources` in that file and NOTICE.\n */\n',
  ...designs.map(design => `/* ${design.name}, ${design.dark ? 'dark' : 'light'} */\n` + (design.neutral
    ? neutralBlock(STORED[design.id] ?? design.id, design)
    : tokenBlocks(STORED[design.id] ?? design.id, design)))
].join('\n')

if (process.argv.includes('--check')) {
  if (readFileSync(TARGET, 'utf8') !== sheet) {
    console.error('src/assets/designs.css is not what designs.json gives: pnpm --dir web run generate:designs')
    process.exit(1)
  }
} else {
  writeFileSync(TARGET, sheet)
}
