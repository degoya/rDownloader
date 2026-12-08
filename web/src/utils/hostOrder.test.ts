/** RD-1540-03: which hosters the order per hoster offers, and a row's accounts in order. */
import { describe, expect, it } from 'vitest'

import type { Account } from '@/api/types'

import { coveringAccounts, hostKey, moved, offeredHosters, rowAccounts } from './hostOrder'

const account = (id: string, enabled = true) => ({ id, label: id, provider: id, enabled }) as unknown as Account

const ACCOUNTS = [account('real'), account('all'), account('off', false)]
const CATALOGUES = {
  real: ['rapidgator.net', 'nitroflare.com', 'www.ddownload.com'],
  all: ['RapidGator.net', 'ddownload.com', 'katfile.com'],
  off: ['katfile.com', 'nitroflare.com']
}

describe('the order per hoster', () => {
  it('offers only hosters at least two active accounts cover', () => {
    expect(offeredHosters(ACCOUNTS, CATALOGUES, [])).toEqual(['ddownload.com', 'rapidgator.net'])
  })

  it('offers no hoster a row already names', () => {
    expect(offeredHosters(ACCOUNTS, CATALOGUES, ['www.rapidgator.net'])).toEqual(['ddownload.com'])
  })

  it('reads a host as the service keys it', () => {
    expect(hostKey(' WWW.RapidGator.net ')).toBe('rapidgator.net')
    expect(coveringAccounts(ACCOUNTS, CATALOGUES, 'cdn.rapidgator.net').map(entry => entry.id)).toEqual(['real', 'all'])
  })

  it('puts the row\'s accounts first, the others after, and drops one that is gone', () => {
    const covering = coveringAccounts(ACCOUNTS, CATALOGUES, 'rapidgator.net')
    expect(rowAccounts(['all', 'deleted'], covering).map(entry => entry.id)).toEqual(['all', 'real'])
  })

  it('moves an account one step and leaves the ends alone', () => {
    expect(moved(['a', 'b', 'c'], 2, -1)).toEqual(['a', 'c', 'b'])
    expect(moved(['a', 'b', 'c'], 0, -1)).toEqual(['a', 'b', 'c'])
    expect(moved(['a', 'b', 'c'], 2, 1)).toEqual(['a', 'b', 'c'])
  })
})
