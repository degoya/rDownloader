<script setup lang="ts">
/**
 * *Accounts* (RD-1120-23): the provider accounts and, on a tab of their own, the sign-ins for
 * protected sites, which were *Network › Authentication* — both are how rDownloader gets into a
 * site. The setup wizard embeds the accounts alone, under its own step heading.
 */
import SettingsAccountsCard from '@/components/settings/SettingsAccountsCard.vue'
import SettingsAuthProfilesCard from '@/components/settings/SettingsAuthProfilesCard.vue'
import SettingsCrossLink from '@/components/settings/SettingsCrossLink.vue'
import SettingsHostOrderCard from '@/components/settings/SettingsHostOrderCard.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'

defineProps<{ hideHeader?: boolean }>()
/** Owned by the settings view, which keeps it in the address; the wizard shows no tabs. */
const activeTab = defineModel<string>('subTab', { default: 'accounts' })
</script>

<template>
  <SettingsAccountsCard v-if="hideHeader" embedded />
  <SettingsPage v-else v-model:sub-tab="activeTab" section="accounts">
    <template #intro>
      <SettingsCrossLink class="mt-2" anchor="interface.nzb_hand_over" />
    </template>
    <template #accounts>
      <div class="space-y-6">
        <SettingsAccountsCard />
        <SettingsHostOrderCard />
      </div>
    </template>
    <template #logins>
      <SettingsAuthProfilesCard />
    </template>
  </SettingsPage>
</template>
