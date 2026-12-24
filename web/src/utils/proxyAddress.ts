import { sameServer } from '@/utils/credentialAddress'

/**
 * Whether two proxy addresses name the same proxy: scheme, host and port, as the server's
 * `same_proxy` compares them (RD-1200-06). A stored password is kept only for the same proxy;
 * any other address asks for it again. An address that does not parse names no proxy yet.
 */
export function sameProxyAddress(stored: string, entered: string): boolean {
  return sameServer(stored, entered)
}
