<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { api, responseError } from '@/api/client'
import { useProxyProfiles } from '@/stores/proxyProfiles'
import type { NetworkInterface, Settings, TorrentEngineCapabilities, TorrentPortTest } from '@/api/types'
import { NO_SELECTION, optionalSelection, selectionValue } from '@/utils/select'
import { MIB, byteModel } from '@/utils/format'
import SectionHeader from '@/components/SectionHeader.vue'
import NumberWithUnit from '@/components/NumberWithUnit.vue'
import SearchableSelect from '@/components/SearchableSelect.vue'
import { DECIMAL, PLAIN, RATIO, WHOLE } from '@/utils/numberInput'
import SettingsCrossLink from '@/components/settings/SettingsCrossLink.vue'

const settings = defineModel<Settings>({ required: true })

/** Interfaces the engine can bind to, plus the "all interfaces" default. */
const interfaces = ref<NetworkInterface[]>([])
const { proxies, fetchProxies } = useProxyProfiles()
const proxyItems = computed(() => [
  { label: t('settings.torrent.proxy.none'), value: NO_SELECTION },
  ...proxies.value
    .filter(profile => profile.kind === 'socks5')
    .map(profile => ({ label: profile.name, value: profile.id }))
])
const proxyProfile = computed({
  get: () => optionalSelection(settings.value.torrent_proxy_profile_id),
  set: (value: string) => { settings.value.torrent_proxy_profile_id = selectionValue(value) }
})
const announcePort = computed({
  get: () => settings.value.torrent_announce_port ?? null,
  set: (value: number | null) => { settings.value.torrent_announce_port = value && value > 0 ? value : null }
})
const capabilities = ref<TorrentEngineCapabilities | null>(null)
const interfaceItems = computed(() => [
  { label: t('settings.torrent.bind_interface.any'), value: NO_SELECTION },
  ...interfaces.value
    .filter(entry => !entry.loopback)
    .map(entry => ({ label: `${entry.name} (${entry.addresses.join(', ')})`, value: entry.name }))
])
const bindInterface = computed({
  get: () => optionalSelection(settings.value.torrent_bind_interface),
  set: (value: string) => { settings.value.torrent_bind_interface = selectionValue(value) }
})
const listenModeItems = computed(() =>
  (['tcp_and_utp', 'tcp_only', 'utp_only'] as const).map(value => ({
    label: t(`settings.torrent.listen_mode.${value}`),
    value
  }))
)
const blocklistUrl = computed({
  get: () => settings.value.torrent_ip_blocklist_url ?? '',
  set: (value: string) => { settings.value.torrent_ip_blocklist_url = value.trim() || null }
})
const peerLimit = computed({
  get: () => settings.value.torrent_peer_limit ?? null,
  set: (value: number | null) => { settings.value.torrent_peer_limit = value && value > 0 ? value : null }
})
const maxActiveSeeds = computed({
  get: () => settings.value.torrent_max_active_seeds ?? null,
  set: (value: number | null) => { settings.value.torrent_max_active_seeds = value && value > 0 ? value : null }
})

/** The last port test of the saved settings, asked of this machine alone (RD-1240-16). */
const portTest = ref<TorrentPortTest | null>(null)
const portTestError = ref<string | null>(null)
const portTesting = ref(false)
async function testPort(): Promise<void> {
  portTesting.value = true
  portTestError.value = null
  const response = await api.POST('/api/v1/torrents/network/port-test')
  portTesting.value = false
  portTest.value = response.data ?? null
  if (!response.data) portTestError.value = responseError(response)
}
const PORT_TEST_COLORS = {
  reachable: 'success',
  listening: 'warning',
  not_listening: 'error',
  unavailable: 'error'
} as const
const portTestTitle = computed(() => {
  const report = portTest.value
  if (!report) return ''
  // A fixed port another program holds is named as such, not as the engine's start error (RD-1250-04).
  if (report.verdict === 'unavailable' && report.port_in_use != null) {
    return t('settings.torrent.port_in_use', { port: report.port_in_use })
  }
  return t(`settings.torrent.port_test.verdict.${report.verdict}`, {
    port: report.listen_port ?? '–',
    error: report.error ?? ''
  })
})
const portTestDetails = computed(() => {
  const report = portTest.value
  if (!report) return ''
  // UPnP was asked for but left out, e.g. on a system without CA certificates (RD-1500-01).
  const upnp = report.upnp_skipped ? t(`server.codes.${report.upnp_skipped.code}`) : ''
  if (report.verdict === 'unavailable') return upnp
  const counts = t('settings.torrent.port_test.details', {
    torrents: report.live_torrents,
    peers: report.incoming_peers
  })
  // A rebuild onto a held port was refused: the engine runs on, on its previous port.
  const conflict = report.port_in_use != null ? `${t('settings.torrent.port_in_use', { port: report.port_in_use })} ` : ''
  const details = conflict + (report.peer_proxy_configured ? `${counts}. ${t('settings.torrent.port_test.proxy_hint')}` : counts)
  return upnp ? `${details}. ${upnp}` : details
})

onMounted(async () => {
  const [found, matrix] = await Promise.all([
    api.GET('/api/v1/torrents/network/interfaces'),
    api.GET('/api/v1/torrents/capabilities'),
    fetchProxies()
  ])
  if (found.data) interfaces.value = found.data
  if (matrix.data) capabilities.value = matrix.data
})
const { t } = useI18n()

/** Seeding is a form of sharing, so the sharing switch is the outer one of the two. */
const seeding = computed(() => settings.value.torrent_sharing_enabled && settings.value.torrent_seeding_enabled)

const listenPort = computed({
  get: () => settings.value.torrent_listen_port ?? undefined,
  set: (value: number | undefined) => {
    settings.value.torrent_listen_port = value && Number.isFinite(value) ? value : null
  }
})
const seedTime = computed({
  get: () => settings.value.torrent_seed_time_minutes ?? undefined,
  set: (value: number | undefined) => {
    settings.value.torrent_seed_time_minutes = value && Number.isFinite(value) ? value : null
  }
})
const uploadLimitMiB = byteModel(
  () => settings.value.torrent_upload_limit_bytes_per_second,
  (raw) => { settings.value.torrent_upload_limit_bytes_per_second = raw },
  MIB
)
</script>

<template>
  <UCard as="section" data-settings-anchor="torrent.settings" :ui="{ body: 'space-y-4' }">
    <div>
      <SectionHeader
        :eyebrow="t('settings.torrent.eyebrow')"
        :title="t('settings.torrent.title')"
        :description="t('settings.torrent.description')"
        level="sub"
      />
    </div>
    <UFormField :label="t('settings.torrent.sharing.label')" orientation="horizontal">
      <template #description>
        {{ t('settings.torrent.sharing.description') }}
        <span v-if="!settings.torrent_sharing_enabled" class="mt-1 block text-warning">
          {{ t('settings.torrent.sharing.leech_only_warning') }}
        </span>
      </template>
      <USwitch v-model="settings.torrent_sharing_enabled" data-testid="torrent-sharing" />
    </UFormField>
    <UFormField data-settings-anchor="torrent.upload_limit" :label="t('settings.torrent.upload_limit.label')" :description="t('settings.torrent.upload_limit.description')">
      <NumberWithUnit v-model="uploadLimitMiB" unit="MiB/s" :min="0" :format-options="DECIMAL" :step-snapping="false" :disabled="!settings.torrent_sharing_enabled" class="w-full" />
    </UFormField>
    <SettingsCrossLink class="-mt-3" anchor="bandwidth.upload_limit" title-key="settings.upload_limit.label" />
    <UFormField :label="t('settings.torrent.seeding.label')" :description="t('settings.torrent.seeding.description')" orientation="horizontal">
      <USwitch v-model="settings.torrent_seeding_enabled" :disabled="!settings.torrent_sharing_enabled" />
    </UFormField>
    <UFormField data-settings-anchor="torrent.seed_ratio" :label="t('settings.torrent.seed_ratio.label')" :description="t('settings.torrent.seed_ratio.description')">
      <UInputNumber v-model="settings.torrent_seed_ratio" required :min="0" :max="100" :format-options="RATIO" :step-snapping="false" :disabled="!seeding" class="w-full" />
    </UFormField>
    <UFormField :label="t('settings.torrent.seed_time.label')" :description="t('settings.torrent.seed_time.description')">
      <NumberWithUnit v-model="seedTime" unit="min" :min="1" :format-options="WHOLE" :disabled="!seeding" class="w-full" />
    </UFormField>
    <UFormField data-settings-anchor="torrent.max_active_seeds" :label="t('settings.torrent.max_active_seeds.label')" :description="t('settings.torrent.max_active_seeds.description')">
      <UInputNumber v-model="maxActiveSeeds" :min="0" :max="500" :format-options="WHOLE" :disabled="!seeding" class="w-full" />
    </UFormField>
    <UFormField data-settings-anchor="torrent.max_active_downloads" :label="t('settings.torrent.max_active_downloads.label')" :description="t('settings.torrent.max_active_downloads.description')">
      <UInputNumber v-model="settings.torrent_max_active_downloads" required :min="1" :max="32" :format-options="WHOLE" class="w-full" />
    </UFormField>
    <UFormField
      data-settings-anchor="torrent.bind_interface"
      v-if="capabilities?.interface_binding"
      :label="t('settings.torrent.bind_interface.label')"
      :description="t('settings.torrent.bind_interface.description')"
    >
      <USelect v-model="bindInterface" :items="interfaceItems" value-key="value" class="w-full" />
    </UFormField>
    <UFormField
      data-settings-anchor="torrent.kill_switch"
      v-if="capabilities?.interface_binding"
      :label="t('settings.torrent.kill_switch.label')"
      :description="t('settings.torrent.kill_switch.description')"
      orientation="horizontal"
    >
      <USwitch v-model="settings.torrent_kill_switch_enabled" :disabled="!settings.torrent_bind_interface" />
    </UFormField>
    <UFormField
      :label="t('settings.torrent.listen_mode.label')"
      :description="t('settings.torrent.listen_mode.description')"
    >
      <USelect v-model="settings.torrent_listen_mode" :items="listenModeItems" value-key="value" class="w-full" />
    </UFormField>
    <UFormField data-settings-anchor="torrent.listen_port" :label="t('settings.torrent.listen_port.label')" :description="t('settings.torrent.listen_port.description')">
      <UInputNumber v-model="listenPort" :min="1" :max="65535" :format-options="PLAIN" class="w-full" />
    </UFormField>
    <UFormField
      :label="t('settings.torrent.peer_limit.label')"
      :description="t('settings.torrent.peer_limit.description')"
    >
      <UInputNumber v-model="peerLimit" :min="0" :format-options="WHOLE" class="w-full" />
    </UFormField>
    <UFormField
      v-if="capabilities?.socks5_peer_proxy"
      :label="t('settings.torrent.proxy.label')"
      :description="t('settings.torrent.proxy.description')"
    >
      <SearchableSelect v-model="proxyProfile" :items="proxyItems" class="w-full" />
    </UFormField>
    <SettingsCrossLink v-if="capabilities?.socks5_peer_proxy" class="-mt-3" anchor="network.proxies" />
    <UFormField
      data-settings-anchor="torrent.upnp"
      v-if="capabilities?.upnp"
      :label="t('settings.torrent.upnp.label')"
      :description="t('settings.torrent.upnp.description')"
      orientation="horizontal"
    >
      <USwitch v-model="settings.torrent_upnp_enabled" />
    </UFormField>
    <UFormField
      :label="t('settings.torrent.announce_port.label')"
      :description="t('settings.torrent.announce_port.description')"
    >
      <UInputNumber v-model="announcePort" :min="0" :max="65535" :format-options="PLAIN" class="w-full" />
    </UFormField>
    <UFormField
      data-settings-anchor="torrent.port_test"
      :label="t('settings.torrent.port_test.label')"
      :description="t('settings.torrent.port_test.description')"
    >
      <div class="space-y-2">
        <UButton
          :label="t('settings.torrent.port_test.action')"
          icon="i-lucide-radar"
          color="neutral"
          variant="outline"
          size="sm"
          :loading="portTesting"
          data-testid="torrent-port-test"
          @click="testPort"
        />
        <UAlert
          v-if="portTest"
          :color="PORT_TEST_COLORS[portTest.verdict]"
          variant="subtle"
          :title="portTestTitle"
          :description="portTestDetails || undefined"
          data-testid="torrent-port-test-result"
        />
        <UAlert v-else-if="portTestError" color="error" role="alert" variant="subtle" :title="portTestError" />
      </div>
    </UFormField>
    <UFormField
      data-settings-anchor="torrent.blocklist"
      v-if="capabilities?.ip_blocklist_url"
      :label="t('settings.torrent.blocklist.label')"
      :description="t('settings.torrent.blocklist.description')"
    >
      <UInput v-model="blocklistUrl" type="url" placeholder="https://example.com/blocklist.txt" class="w-full" />
    </UFormField>
    <UFormField
      data-settings-anchor="torrent.local_trackers"
      :label="t('settings.torrent.local_trackers.label')"
      :description="t('settings.torrent.local_trackers.description')"
      orientation="horizontal"
    >
      <USwitch v-model="settings.torrent_local_trackers_allowed" />
    </UFormField>
    <UFormField
      :label="t('settings.torrent.peer_addresses.label')"
      :description="t('settings.torrent.peer_addresses.description')"
      orientation="horizontal"
    >
      <USwitch v-model="settings.torrent_peer_addresses_visible" />
    </UFormField>
    <p class="text-xs leading-5 text-muted">{{ t('settings.torrent.restart_hint') }}</p>
  </UCard>
</template>
