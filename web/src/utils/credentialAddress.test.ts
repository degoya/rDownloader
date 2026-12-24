import { describe, expect, it } from 'vitest'

import { sameHost, sameNotificationAddress, sameServer } from './credentialAddress'

/** The same cases the server's `rd_api_core::credential_address` is held to (RD-1650-08). */
describe('the address a stored credential belongs to', () => {
  it('is the same in another spelling', () => {
    for (const [left, right] of [
      ['https://api.example/v1', 'https://API.Example/v2?q=1'],
      ['https://api.example', 'https://api.example:443/'],
      ['https://api.example.', 'https://api.example'],
      ['https://[2001:db8::1]', 'https://[2001:0DB8:0:0:0:0:0:1]:443']
    ] as const) expect(sameServer(left, right), `${left} ${right}`).toBe(true)
    expect(sameHost('News.Example.', ' news.example')).toBe(true)
    expect(sameHost('2001:db8::1', '[2001:DB8:0::1]')).toBe(true)
  })

  it('is another one with another scheme, host or port', () => {
    for (const moved of [
      'http://api.example/v1', 'https://api.example:8443/v1', 'https://api.example.net/v1',
      'https://api.example@other.example/v1', 'not an address'
    ]) expect(sameServer('https://api.example/v1', moved), moved).toBe(false)
    expect(sameHost('news-a.example', 'news-b.example')).toBe(false)
    expect(sameHost('news-a.example', '')).toBe(false)
  })

  it('is decided per kind for a notification target', () => {
    const plugin = (endpoint: string, plugin_id = 'one') => ({ kind: 'plugin', endpoint, config: { plugin_id } }) as const
    expect(sameNotificationAddress(plugin('downloads'), plugin('films'))).toBe(true)
    expect(sameNotificationAddress(plugin('downloads'), plugin('downloads', 'two'))).toBe(false)
    expect(sameNotificationAddress(plugin('downloads'), plugin('https://ntfy.example/downloads'))).toBe(false)
    expect(sameNotificationAddress(plugin('https://ntfy.example/a'), plugin('https://NTFY.example/b'))).toBe(true)

    const webhook = (endpoint: string) => ({ kind: 'webhook', endpoint, config: {} }) as const
    expect(sameNotificationAddress(webhook('https://a.example'), webhook('https://b.example'))).toBe(true)
    expect(sameNotificationAddress(webhook('a.example'), { kind: 'smtp', endpoint: 'a.example', config: {} })).toBe(false)

    const mail = (config: Record<string, unknown>) => ({ kind: 'smtp', endpoint: 'mail.example', config }) as const
    expect(sameNotificationAddress(mail({}), mail({ tls: 'starttls', port: 587 }))).toBe(true)
    expect(sameNotificationAddress(mail({}), mail({ tls: 'none', port: 587 }))).toBe(false)
  })
})
