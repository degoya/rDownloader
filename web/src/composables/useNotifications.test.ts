/** RD-1650-24: the tab asks the service anew before it leaves a message to push. */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

const service = vi.hoisted(() => ({
  device: [] as string[] | null,
  rules: { ok: true, data: [] } as unknown,
  targets: { ok: true, data: [] } as unknown
}))
vi.mock('@/api/client', () => apiClientMock({ GET: vi.fn(async () => ({ data: { notifications_quiet_until: null } })) }))
vi.mock('@/composables/useWebPush', () => ({ readPushEvents: async () => service.device }))
vi.mock('@/api/webPush', () => ({
  listNotificationRules: async () => service.rules,
  listNotificationTargets: async () => service.targets
}))

const shown = vi.fn()
class NotificationStub {
  static permission = 'granted'
  onclick: (() => void) | null = null
  constructor(title: string) { shown(title) }
}
vi.stubGlobal('Notification', NotificationStub)
localStorage.setItem('rd.notifications', 'true')

const { useNotifications } = await import('./useNotifications')
const { settle } = await import('@/test/mount')

const RULE = { enabled: true, target_id: 't1', events: [], category_id: null, min_severity: 'info' }

async function fail(): Promise<number> {
  shown.mockClear()
  useNotifications().notify('Download failed', undefined, { pushEvent: 'package_failed' })
  await settle()
  return shown.mock.calls.length
}

describe('useNotifications beside push', () => {
  beforeEach(() => {
    service.device = []
    service.rules = { ok: true, data: [RULE] }
    service.targets = { ok: true, data: [{ id: 't1', enabled: true, kind: 'web_push' }] }
  })

  it('stays silent while the service pushes, and shows again once the rule is switched off', async () => {
    expect(await fail()).toBe(0)
    service.rules = { ok: true, data: [{ ...RULE, enabled: false }] }
    expect(await fail()).toBe(1)
  })

  it('shows what push would bring when the service does not answer', async () => {
    service.rules = { ok: false, message: null }
    expect(await fail()).toBe(1)
  })

  it('shows again once the service has dropped the subscription', async () => {
    expect(await fail()).toBe(0)
    service.device = null
    expect(await fail()).toBe(1)
  })
})
