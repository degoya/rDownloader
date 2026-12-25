// The keychain of a macOS runner's job (RD-1680-03): locked and unlocked by file name, and the
// agent's question whether its token can be read. Every call has a deadline and is killed at it,
// so a dialog nobody answers fails the run instead of holding it up.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { realpathSync } from 'node:fs'

/** What `rdownloader-capture __is-capture-token-readable` ends with. */
export const ANSWER = { readable: 5, noEntry: 3, closed: 4 }

const QUESTION = '__is-capture-token-readable'

/**
 * The job's keychain as the workflow names it, or null without one: somebody's own Mac. It has to
 * be the default keychain, because that is the one the agent uses; any other is left alone.
 */
export function jobKeychain(security = '/usr/bin/security') {
  const { RD_E2E_KEYCHAIN: file, RD_E2E_KEYCHAIN_PASSWORD: password } = process.env
  if (!file || !password) return null

  const run = (...args) => {
    const result = spawnSync(security, args, { encoding: 'utf8', timeout: 20_000, killSignal: 'SIGKILL' })
    // Not the arguments: one of them is the password.
    assert.equal(result.status, 0, `security ${args[0]}: ${result.error ?? result.stderr}`)
    return result.stdout
  }
  const standard = run('default-keychain', '-d', 'user').trim().replace(/^"|"$/g, '')
  assert.equal(realpathSync(standard), realpathSync(file), 'RD_E2E_KEYCHAIN is not the default keychain')

  return {
    /** Fails without the entry. Reads its attributes only, never the token. */
    assertHolds: (service, account) => run('find-generic-password', '-s', service, '-a', account, file),
    lock: () => run('lock-keychain', file),
    unlock: () => run('unlock-keychain', '-p', password, file)
  }
}

/** The exit code of the agent's question, which writes nothing and never waits for an answer. */
export function askWhetherReadable(binary, env) {
  // The agent gives the same question 20 s before it ends it.
  const result = spawnSync(binary, [QUESTION], { env, timeout: 20_000, killSignal: 'SIGKILL' })
  assert.ifError(result.error)
  assert.equal(result.stdout.length + result.stderr.length, 0, 'the question answers by its exit code only')
  return result.status
}
