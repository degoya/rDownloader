<script setup lang="ts">
/**
 * *Clients & API* (RD-1120-23, owner's decision B): what talks to this server. The desktop capture
 * agent and the browser extension are paired here — the extension on a tab of its own, which
 * until now only the setup wizard and a waiting account opened as a dialog — and the API and MCP
 * tokens are issued here.
 *
 * Both pairings hand out a capture token, so both cards show the one list of paired clients;
 * it is read once for the page. Desktop also carries what the agent does once it runs: its
 * clipboard pause and its shortcuts (RD-1180-01, RD-1180-03), which the card reads itself.
 *
 * API & MCP carries the cards of the settings document on this page: what Sonarr and Radarr may
 * remove (RD-1780-01), and the aria2 JSON-RPC switch (RD-1240-11), whose secret is a token
 * issued on the card above it.
 */
import { onMounted, ref } from 'vue'

import { responseError } from '@/api/client'
import type { CaptureToken, Settings } from '@/api/types'
import CaptureAgentCard from '@/components/settings/CaptureAgentCard.vue'
import CapturePairingCard from '@/components/settings/CapturePairingCard.vue'
import ExtensionPairingGuide from '@/components/settings/ExtensionPairingGuide.vue'
import SettingsAriaRpcCard from '@/components/settings/SettingsAriaRpcCard.vue'
import SettingsDocumentGate from '@/components/settings/SettingsDocumentGate.vue'
import SettingsMcpAccess from '@/components/settings/SettingsMcpAccess.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'
import SettingsTorrentRemovalCard from '@/components/settings/SettingsTorrentRemovalCard.vue'
import { useFetchState } from '@/composables/useFetchState'
import { useCaptureAgentsStore } from '@/stores/sharedResources'

/** Owned by the settings view, which keeps it in the address. */
const activeTab = defineModel<string>('subTab', { required: true })
/** The settings document, for the two switches on API & MCP. */
const settings = defineModel<Settings>()
const agents = ref<CaptureToken[]>([])
const { loading, loadError, load: trackLoad } = useFetchState()

onMounted(() => {
  void loadAgents()
})

async function loadAgents(): Promise<void> {
  await trackLoad(async () => {
    const response = await useCaptureAgentsStore().fetchAgents()
    if (!response.data) return responseError(response)
    agents.value = response.data
    return null
  })
}
</script>

<template>
  <SettingsPage v-model:sub-tab="activeTab" section="clients">
    <template #desktop>
      <UCard as="section" data-settings-anchor="clients.desktop">
        <CapturePairingCard v-model="agents" :loading="loading" :load-error="loadError" />
      </UCard>
      <!-- What the paired agent does: clipboard pause and shortcuts (RD-1180-01, RD-1180-03). -->
      <UCard as="section" class="mt-6" data-settings-anchor="clients.desktop_agent">
        <CaptureAgentCard />
      </UCard>
    </template>
    <template #browser>
      <UCard as="section" data-settings-anchor="clients.browser" :ui="{ body: 'space-y-5' }">
        <ExtensionPairingGuide />
        <CapturePairingCard v-model="agents" extension :loading="loading" :load-error="loadError" />
      </UCard>
    </template>
    <template #api>
      <div class="space-y-6">
        <SettingsMcpAccess />
        <SettingsDocumentGate v-if="settings">
          <SettingsTorrentRemovalCard v-model="settings" />
          <SettingsAriaRpcCard v-model="settings" class="mt-6" />
        </SettingsDocumentGate>
      </div>
    </template>
  </SettingsPage>
</template>
