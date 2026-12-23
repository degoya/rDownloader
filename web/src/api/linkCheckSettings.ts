import type { Settings } from './types'

/** The settings document with the switch the regenerated schema will carry (RD-1640-02). */
export type LinkCheckSettings = Settings & {
  /** Checks a link no account can check at its hoster, without an account; on by default. */
  check_links_at_hoster?: boolean
}
