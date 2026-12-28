import { describe, expect, it } from 'vitest'

import { suggestedFolder } from './suggestedFolder'

describe('suggestedFolder', () => {
  it('offers the download folder, or one below it per location', () => {
    expect(suggestedFolder('/data/downloads', null)).toBe('/data/downloads')
    expect(suggestedFolder('/data/downloads', 'Series')).toBe('/data/downloads/Series')
    expect(suggestedFolder('D:\\Downloads', 'Series')).toBe('D:\\Downloads\\Series')
  })

  it('never leaves the folder, whatever the location is called', () => {
    expect(suggestedFolder('/data', '../../etc')).toBe('/data/-..-etc')
    expect(suggestedFolder('/data', '..')).toBe('/data/downloads')
  })
})
