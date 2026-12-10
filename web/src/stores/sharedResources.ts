import { defineStore } from 'pinia'

import { api } from '@/api/client'
import type { AuthProfile, CaptureToken, ObjectStorageProfile, Provider, StorageRoot } from '@/api/types'
import type { components } from '@/api/schema'

import { sharedRead } from './sharedRead'

/**
 * The resources several views read, one `sharedRead` store each (RD-1560-19): each route has its
 * one `api.GET` here, and the components that open together share the request. A resource with an
 * event of its own is followed on it; the others (storage roots, the setup status, the object
 * storage profiles) have none and are read when a view opens, as before.
 */

/** The auth profiles: the settings card, the per-job selector and a candidate's cookie picker. */
export const useAuthProfilesStore = defineStore('authProfiles', () => {
  const shared = sharedRead(() => api.GET('/api/v1/auth-profiles'), [] as AuthProfile[], ['auth_profile.changed'])
  return { authProfiles: shared.value, fetchAuthProfiles: shared.load, follow: shared.follow, keepCurrent: shared.keepCurrent }
})

/** The paired capture agents and extensions: the clients tab, the system tab, the wizard, the modal. */
export const useCaptureAgentsStore = defineStore('captureAgents', () => {
  const shared = sharedRead(() => api.GET('/api/v1/capture/agents'), [] as CaptureToken[], ['capture.changed'])
  return { agents: shared.value, fetchAgents: shared.load, follow: shared.follow }
})

/** The storage roots: the routing tab, the wizard, the automations and the torrent move. */
export const useStorageRootsStore = defineStore('storageRoots', () => {
  const shared = sharedRead(() => api.GET('/api/v1/storage-roots'), [] as StorageRoot[])
  return { roots: shared.value, fetchRoots: shared.load }
})

type SetupStatus = components['schemas']['SetupStatus']

/** The setup status: the session's wizard decision, the wizard's counts, the readiness card. */
export const useSetupStatusStore = defineStore('setupStatus', () => {
  const shared = sharedRead(() => api.GET('/api/v1/setup/status'), null as SetupStatus | null)
  return { status: shared.value, fetchStatus: shared.load }
})

/**
 * The provider catalogue, computed from the installed plugins. Followed on
 * `plugin_catalog.changed`, not `plugin.changed`: the route costs `Config`, and `plugin.changed`
 * is delivered at `Admin` only.
 */
export const useProvidersStore = defineStore('providers', () => {
  const shared = sharedRead(() => api.GET('/api/v1/providers'), [] as Provider[], ['plugin_catalog.changed'])
  return { providers: shared.value, fetchProviders: shared.load, follow: shared.follow }
})

/** The object storage profiles: the settings card, the backup destinations, the upload pickers. */
export const useObjectStorageProfilesStore = defineStore('objectStorageProfiles', () => {
  const shared = sharedRead(() => api.GET('/api/v1/object-storage/profiles'), [] as ObjectStorageProfile[])
  return { profiles: shared.value, fetchProfiles: shared.load }
})

/** A container a remote-job plugin may declare it takes, as the providers route filters by. */
type RemoteJobContainer = 'torrent' | 'nzb'

function remoteJobProviders(container: RemoteJobContainer | null) {
  return sharedRead(
    () => api.GET('/api/v1/remote-jobs/providers', { params: { query: container ? { container } : {} } }),
    null as string[] | null,
    ['plugin_catalog.changed']
  )
}

/**
 * The provider slugs a remote-job plugin runs jobs on, one shared copy per container filter: the
 * package and NZB hand-overs of every LinkGrabber row and the remote-job form. A copy is `null`
 * until it was answered once, and followed on `plugin_catalog.changed` while a component follows
 * it (the form, RD-1560-43); the hand-overs re-read it themselves with the accounts, on that event
 * and on `account.changed`.
 */
export const useRemoteJobProvidersStore = defineStore('remoteJobProviders', () => {
  const reads = new Map<RemoteJobContainer | null, ReturnType<typeof remoteJobProviders>>()

  function shared(container: RemoteJobContainer | null) {
    let read = reads.get(container)
    if (!read) {
      read = remoteJobProviders(container)
      reads.set(container, read)
    }
    return read
  }

  /** The slugs for `container` (`null`: any source), read now and shared with every caller. */
  function fetchProviders(container: RemoteJobContainer | null = null) {
    return shared(container).load()
  }

  /** The shared copy for `container`: reactive, `null` until answered. */
  function providers(container: RemoteJobContainer | null = null) {
    return shared(container).value
  }

  /** From a component's setup: keeps the copy for `container` current while the component lives. */
  function follow(container: RemoteJobContainer | null = null) {
    shared(container).follow()
  }

  return { providers, fetchProviders, follow }
})
