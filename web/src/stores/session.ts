import { defineStore } from 'pinia'
import { until } from '@vueuse/core'
import { computed, ref, watch } from 'vue'

import { api, responseError } from '@/api/client'
import type { components } from '@/api/schema'
import { currentLocale } from '@/i18n'
import { loadPluginMessages, setPluginMessagesAvailable } from '@/i18n/plugins'
import { leaveFor } from '@/utils/identityProvider'
import { PasskeyAbort, getAssertion, passkeysSupported, publicKeyOptions } from '@/webauthn'
import { useSetupStatusStore } from '@/stores/sharedResources'

export const useSessionStore = defineStore('session', () => {
  const initialized = ref(false)
  const setupRequired = ref(false)
  /** Nobody set anything up here, so a full backup can be restored instead (RD-1720-06). */
  const restoreOffered = ref(false)
  /** A backup is being restored into this installation, here or in another browser. */
  const setupRestoring = ref(false)
  const authenticated = ref(false)
  /** The password was right and a code from the authenticator app is still needed. */
  const mfaRequired = ref(false)
  const loginDisabled = ref(false)
  /** A passkey is enrolled and this browser can use one, so the sign-in screen offers it. */
  const passkeyOffered = ref(false)
  /**
   * What the sign-in button calls the identity provider, when signing in there is possible
   * (RD-190-15): a provider configured, an identity linked and an external URL to come back to.
   */
  const providerName = ref<string | null>(null)
  /** The password form is offered; off only after a proven sign-in through the provider (D3). */
  const passwordLogin = ref(true)
  /** The choice to stay signed in is offered (RD-1750-05), and this session was opened with it. */
  const stayOffered = ref(false)
  const staysSignedIn = ref(false)
  const signedInWith = ref<components['schemas']['SignInMethod'] | null>(null)
  /** When a session was ended because its cookie was used in two places, until dismissed. */
  const copiedSessionAt = ref<string | null>(null)
  const pending = ref(false)
  const error = ref<string | null>(null)
  /**
   * The session ran out while the interface was open (RD-130-09), so the sign-in screen says
   * why it is there instead of looking like the service forgot who this was.
   */
  const expired = ref(false)

  // Pessimistic default: an install that has run before must never flash the wizard while
  // `/setup/status` is still in flight.
  const wizardCompleted = ref(true)
  const wizardActive = ref(false)
  const wizardRerun = ref(false)
  // Set by the wizard's final step; the tour can only start once the control room is mounted.
  const tourPending = ref(false)

  const ready = computed(() => initialized.value && authenticated.value)
  /**
   * New access is confirmed by a session only (RD-1750-06): with the sign-in switched off for this
   * computer there is none, unless this browser signed in all the same.
   */
  const confirmsNewAccess = computed(() => signedInWith.value !== null || !loginDisabled.value)

  function takeSession(status: components['schemas']['AuthStatus']): void {
    stayOffered.value = status.stay_offered ?? false
    staysSignedIn.value = status.stays_signed_in ?? false
    signedInWith.value = status.signed_in_with ?? null
    copiedSessionAt.value = status.copied_session_at ?? null
  }

  /** What a sign-in opened: how, whether it stays, and whether another one was ended for a copy. */
  async function readSession(): Promise<void> {
    const response = await api.GET('/api/v1/auth/status')
    if (response.data) takeSession(response.data)
  }

  async function initialize(): Promise<void> {
    pending.value = true
    const response = await api.GET('/api/v1/auth/status')
    pending.value = false
    initialized.value = true
    if (response.data) {
      setupRequired.value = response.data.setup_required
      restoreOffered.value = response.data.restore_offered
      setupRestoring.value = response.data.setup_restoring
      authenticated.value = response.data.authenticated
      loginDisabled.value = response.data.login_disabled ?? false
      passkeyOffered.value = (response.data.passkeys_available ?? false) && passkeysSupported()
      providerName.value = response.data.oidc_available
        ? (response.data.oidc_display_name ?? null)
        : null
      passwordLogin.value = response.data.password_login ?? true
      takeSession(response.data)
      error.value = null
      if (setupRequired.value || setupRestoring.value) {
        wizardCompleted.value = false
        wizardActive.value = true
      } else if (authenticated.value) {
        await loadSetupStatus()
      }
    } else {
      error.value = responseError(response)
    }
  }

  /** Reads derived wizard completion; opens the wizard when setup is still outstanding. */
  async function loadSetupStatus(): Promise<void> {
    const response = await useSetupStatusStore().fetchStatus()
    if (!response.data) return
    wizardCompleted.value = response.data.wizard_completed
    if (!response.data.wizard_completed) wizardActive.value = true
  }

  /**
   * Signs in; on an installation without a password it sets this one first. `timezone` goes with
   * that first password alone (RD-1650-19).
   */
  async function submitPassword(password: string, code?: string, timezone?: string, stay = false): Promise<boolean> {
    pending.value = true
    error.value = null
    if (setupRequired.value) {
      const response = await api.POST('/api/v1/auth/setup', {
        body: timezone ? { password, timezone } : { password }
      })
      if (!response.data) {
        pending.value = false
        error.value = responseError(response)
        return false
      }
      setupRequired.value = false
      pending.value = false
      return submitPassword(password)
    }
    const response = await api.POST('/api/v1/auth/login', {
      body: { password, code: code || null, stay_signed_in: stay }
    })

    if (!response.data) {
      pending.value = false
      // The server asks for the second factor only once the password was accepted, so this is
      // a prompt rather than a failure — showing it as an error would read as "wrong password".
      if ((response.error as { code?: string } | undefined)?.code === 'auth.mfa_required') {
        mfaRequired.value = true
        return false
      }
      error.value = responseError(response)
      return false
    }
    mfaRequired.value = false
    expired.value = false
    authenticated.value = true
    pending.value = false
    // The second covers the resume path: password was set in an earlier, abandoned wizard run.
    await Promise.all([readSession(), loadSetupStatus()])
    return true
  }

  /**
   * Signs in with a passkey, which replaces the password rather than adding to it.
   *
   * The authenticator has already verified the person — a PIN or a fingerprint — before it
   * will sign, so this single step carries both factors. Asking for the password as well
   * would add nothing and cost the reason passkeys are worth having.
   */
  async function submitPasskey(stay = false): Promise<boolean> {
    pending.value = true
    error.value = null
    const started = await api.POST('/api/v1/auth/passkey/challenge')
    if (!started.data) {
      pending.value = false
      error.value = responseError(started)
      return false
    }
    let assertion: unknown
    try {
      assertion = await getAssertion(publicKeyOptions(started.data.options))
    } catch (cause) {
      pending.value = false
      // Cancelling the browser's dialog is a choice, not a failure; saying nothing lets the
      // person simply type their password instead.
      if (!(cause instanceof PasskeyAbort)) error.value = responseError(started)
      return false
    }
    const response = await api.POST('/api/v1/auth/passkey/login', {
      body: {
        ceremony_id: started.data.ceremony_id,
        credential: assertion as Record<string, never>,
        stay_signed_in: stay
      }
    })
    pending.value = false
    if (!response.data) {
      error.value = responseError(response)
      return false
    }
    mfaRequired.value = false
    expired.value = false
    authenticated.value = true
    await Promise.all([readSession(), loadSetupStatus()])
    return true
  }

  /**
   * Signs in through the identity provider: the page goes there and comes back signed in, to the
   * page the sign-in screen covered. Nothing is checked here — the service does all of it.
   */
  async function signInWithProvider(returnTo: string, stay = false): Promise<void> {
    pending.value = true
    error.value = null
    const response = await api.POST('/api/v1/auth/oidc/start', { body: { return_to: returnTo, stay_signed_in: stay } })
    if (response.data) {
      leaveFor(response.data.authorization_url)
      return
    }
    pending.value = false
    error.value = responseError(response)
  }

  /** Closes the notice of a copied session, here and in every browser. */
  async function dismissCopied(): Promise<void> {
    const response = await api.DELETE('/api/v1/sessions/copied')
    if (!response.error) copiedSessionAt.value = null
  }

  /**
   * Ends the session on the server and returns to the sign-in screen (RD-101-19).
   *
   * The local state is cleared whatever the server answered. A logout that failed to reach
   * the service still has to leave this browser signed out -- the alternative is somebody
   * pressing "sign out", seeing an error, and walking away from an open session.
   */
  async function logout(): Promise<void> {
    pending.value = true
    const response = await api.POST('/api/v1/auth/logout')
    pending.value = false
    authenticated.value = false
    mfaRequired.value = false
    wizardActive.value = false
    wizardRerun.value = false
    tourPending.value = false
    expired.value = false
    staysSignedIn.value = false
    signedInWith.value = null
    error.value = response.error ? responseError(response) : null
    // Signing out at the provider too, when that is switched on (D5). The session here is
    // already over; the provider may ask before it ends its own.
    const providerLogout = (response.data as { provider_logout_url?: string | null } | undefined)
      ?.provider_logout_url
    if (providerLogout) leaveFor(providerLogout)
  }

  /**
   * Returns to the sign-in screen because the service no longer accepts this session — it
   * idled out, reached its maximum lifetime, or was ended from another browser (RD-130-09).
   *
   * Only once: the requests that were in flight when it lapsed all come back refused, and
   * the first one is the news. The wizard closes like on a sign-out, because nothing in it can
   * be saved without a session.
   */
  function expire(): void {
    if (!authenticated.value) return
    authenticated.value = false
    mfaRequired.value = false
    wizardActive.value = false
    wizardRerun.value = false
    tourPending.value = false
    staysSignedIn.value = false
    signedInWith.value = null
    error.value = null
    expired.value = true
  }

  let asking = false
  /**
   * A request was refused for want of a session. Signing in once more replaces the session, so a
   * request of any tab that was on its way with the old cookie is refused although this browser is
   * signed in (RD-1750-05): the service is asked before the page and what is typed in it go.
   */
  async function lost(): Promise<void> {
    if (!authenticated.value || asking) return
    asking = true
    await until(pending).toBe(false)
    const response = await api.GET('/api/v1/auth/status')
    asking = false
    if (!response.data) return
    if (response.data.authenticated) takeSession(response.data)
    else expire()
  }

  /** Reopens the wizard from the settings; every step is optional in this mode. */
  function openWizard(): void {
    wizardRerun.value = true
    wizardActive.value = true
  }

  function finishWizard(startTour = false): void {
    wizardActive.value = false
    wizardRerun.value = false
    wizardCompleted.value = true
    tourPending.value = startTour
  }

  /**
   * After a backup was restored: the assistant closes, and what the service says now decides
   * between the sign-in and, for a backup without a password, the password step.
   */
  async function leaveRestore(): Promise<void> {
    await initialize()
    if (!setupRequired.value) wizardActive.value = false
  }

  function consumeTourRequest(): boolean {
    if (!tourPending.value) return false
    tourPending.value = false
    return true
  }

  // Plugin translations sit behind the sign-in, so they can only be fetched once a session
  // exists. Watching the flag covers every way it flips — a reload that restores a session,
  // the password path, the passkey path, and signing out — rather than three call sites that
  // would each have to remember.
  watch(authenticated, (value) => {
    setPluginMessagesAvailable(value)
    if (value) void loadPluginMessages(currentLocale())
  })

  return {
    authenticated,
    confirmsNewAccess,
    copiedSessionAt,
    dismissCopied,
    consumeTourRequest,
    error,
    expire,
    expired,
    finishWizard,
    initialize,
    initialized,
    leaveRestore,
    loadSetupStatus,
    loginDisabled,
    logout,
    lost,
    mfaRequired,
    openWizard,
    passkeyOffered,
    passwordLogin,
    pending,
    providerName,
    ready,
    restoreOffered,
    setupRequired,
    setupRestoring,
    signedInWith,
    signInWithProvider,
    stayOffered,
    staysSignedIn,
    submitPasskey,
    submitPassword,
    tourPending,
    wizardActive,
    wizardCompleted,
    wizardRerun
  }
})
