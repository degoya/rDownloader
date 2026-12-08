import { ref, type Ref } from 'vue'

import { api, responseError } from '@/api/client'
import type { Account } from '@/api/types'

/**
 * *Up* and *down* on an account's row (RD-1540-02): the list's order is the order the
 * multihosters that cover a hoster are offered its links in. A move sends the whole new order
 * and takes the list the service answers with; a refused one leaves the list as it was.
 */
export function useAccountOrder(card: { accounts: Ref<Account[]>, error: Ref<string | null> }) {
  const { accounts, error } = card
  const movingAccountId = ref<string | null>(null)

  async function moveAccount(account: Account, step: -1 | 1): Promise<void> {
    const ids = accounts.value.map(entry => entry.id)
    const from = ids.indexOf(account.id)
    const to = from + step
    if (from < 0 || to < 0 || to >= ids.length) return
    ids.splice(from, 1)
    ids.splice(to, 0, account.id)
    movingAccountId.value = account.id
    error.value = null
    const response = await api.PUT('/api/v1/accounts/order', { body: { account_ids: ids } })
    movingAccountId.value = null
    if (!response.data) {
      error.value = responseError(response)
      return
    }
    accounts.value = response.data
  }

  return { movingAccountId, moveAccount }
}
