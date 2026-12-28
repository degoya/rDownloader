<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { api } from '@/api/client'
import { LOGO_URL } from '@/basePath'
import AppSignature from '@/components/AppSignature.vue'
import SettingsMcpAccess from '@/components/settings/SettingsMcpAccess.vue'
import WizardPairingStep from '@/components/wizard/WizardPairingStep.vue'
import WizardPasswordStep from '@/components/wizard/WizardPasswordStep.vue'
import WizardRestore from '@/components/wizard/WizardRestore.vue'
import WizardSelectionStep from '@/components/wizard/WizardSelectionStep.vue'
import WizardServicesStep from '@/components/wizard/WizardServicesStep.vue'
import WizardStartStep from '@/components/wizard/WizardStartStep.vue'
import WizardStorageStep from '@/components/wizard/WizardStorageStep.vue'
import { useSessionStore } from '@/stores/session'
import { useSetupStatusStore } from '@/stores/sharedResources'

type StepKey = 'password' | 'pairing' | 'storage' | 'mcp' | 'selection' | 'services'

const { t } = useI18n()
const session = useSessionStore()
const endpoint = window.location.host

/**
 * The two ways in (RD-1720-06), asked only where nobody has set anything up. The steps mount after
 * the choice, so none of them takes the focus or asks for a password before it.
 */
const way = ref<'choice' | 'fresh' | 'restore'>(
  session.setupRestoring ? 'restore' : session.restoreOffered && !session.wizardRerun ? 'choice' : 'fresh'
)

// "Your services" comes right before the accounts: what it installs is what they offer (RD-160-05).
const STEP_ORDER: StepKey[] = ['password', 'pairing', 'storage', 'mcp', 'selection', 'services']
// Re-run starts at the top so every step is reviewable; a first run resumes at the first
// step that still has work — the password is already set when the wizard was abandoned.
const current = ref<StepKey>(session.wizardRerun || session.setupRequired ? 'password' : 'pairing')
const storageStep = ref<InstanceType<typeof WizardStorageStep> | null>(null)
const selectionStep = ref<InstanceType<typeof WizardSelectionStep> | null>(null)
const advancing = ref(false)
const finishing = ref(false)
const counts = ref({ storage_roots: 0, capture_agents: 0, accounts: 0, usenet_servers: 0 })
/** Something "Your services" installed runs only from the next start (RD-170-12). */
const restartRequired = ref(false)

const items = computed(() => [
  {
    value: 'password',
    title: t('wizard.steps.password.title'),
    description: t('wizard.steps.password.description'),
    icon: 'i-lucide-key-round',
    // Only the mandatory steps may block progress; in a re-run everything is freely navigable.
    disabled: !session.wizardRerun
  },
  {
    value: 'pairing',
    title: t('wizard.steps.pairing.title'),
    description: t('wizard.steps.pairing.description'),
    icon: 'i-lucide-scan-line',
    disabled: !session.wizardRerun
  },
  {
    value: 'storage',
    title: t('wizard.steps.storage.title'),
    description: t('wizard.steps.storage.description'),
    icon: 'i-lucide-hard-drive',
    disabled: !session.wizardRerun
  },
  {
    value: 'mcp',
    title: t('wizard.steps.mcp.title'),
    description: t('wizard.steps.mcp.description'),
    icon: 'i-lucide-bot',
    disabled: !session.wizardRerun
  },
  {
    value: 'selection',
    title: t('wizard.steps.selection.title'),
    description: t('wizard.steps.selection.description'),
    icon: 'i-lucide-layout-grid',
    disabled: !session.wizardRerun
  },
  {
    value: 'services',
    title: t('wizard.steps.services.title'),
    description: t('wizard.steps.services.description'),
    icon: 'i-lucide-globe',
    disabled: !session.wizardRerun
  }
])

const index = computed(() => STEP_ORDER.indexOf(current.value))
const isLast = computed(() => index.value === STEP_ORDER.length - 1)
const isFirst = computed(() => index.value === 0)
/** Back to the two ways, as long as nothing was set up. */
const choiceOpen = computed(() => session.restoreOffered && session.setupRequired && !session.wizardRerun)

/** The password form owns its own submit button while the password still has to be set. */
const passwordPending = computed(() => current.value === 'password' && session.setupRequired)
/** Storage is mandatory: no way forward until a root exists. */
const blocked = computed(() => current.value === 'storage' && !storageStep.value?.complete)
const skippable = computed(() => ['pairing', 'mcp', 'selection', 'services'].includes(current.value))

onMounted(() => void loadCounts())

async function loadCounts(): Promise<void> {
  // On a first run the password step still has to authenticate; the counts are fetched again
  // from `passwordDone` once there is a session.
  if (!session.authenticated) return
  const response = await useSetupStatusStore().fetchStatus()
  if (!response.data) return
  counts.value = {
    storage_roots: response.data.storage_roots,
    capture_agents: response.data.capture_agents,
    accounts: response.data.accounts,
    usenet_servers: response.data.usenet_servers
  }
}

async function next(): Promise<void> {
  if (blocked.value) return
  advancing.value = true
  if (current.value === 'storage') await storageStep.value?.ensureDefaultCategory()
  // The chosen services install, and the unticked ones go (RD-180-14), before the accounts step
  // opens, and that step mounts afresh and reads the providers then, so it lists them from its
  // first read. A failure stays on the step, which says what failed; "Skip" still moves on. What
  // runs only after a restart it says too.
  const installed = current.value === 'selection' ? await selectionStep.value?.apply() ?? true : true
  if (selectionStep.value?.restartRequired) restartRequired.value = true
  advancing.value = false
  if (!installed) return
  const target = STEP_ORDER[index.value + 1]
  if (target) current.value = target
}

/** Skipping installs and removes nothing: the step's choice is dropped, not applied. */
function skip(): void {
  const target = STEP_ORDER[index.value + 1]
  if (target) current.value = target
}

function back(): void {
  const target = STEP_ORDER[index.value - 1]
  if (target) current.value = target
  else if (choiceOpen.value) way.value = 'choice'
}

function passwordDone(): void {
  // The password of a restored backup that had none: everything else came with it.
  if (!session.wizardRerun && session.wizardCompleted) {
    session.finishWizard(false)
    return
  }
  void loadCounts()
  current.value = 'pairing'
}

async function restored(): Promise<void> {
  await session.leaveRestore()
  way.value = 'fresh'
  current.value = 'password'
}

async function finish(startTour: boolean): Promise<void> {
  finishing.value = true
  await api.POST('/api/v1/setup/complete')
  finishing.value = false
  session.finishWizard(startTour)
}
</script>

<template>
  <main class="signal-grid grid min-h-screen place-items-center p-5">
    <section class="w-full max-w-4xl border border-muted bg-default/95 shadow-2xl shadow-primary/5">
      <div class="h-1 transfer-stripe" />
      <div class="p-6 sm:p-9">
        <header class="mb-8 flex items-start justify-between gap-4">
          <div class="flex items-center gap-3">
            <img :src="LOGO_URL" alt="rDownloader" class="size-11" />
            <div>
              <p class="eyebrow">{{ t('auth.endpoint', { endpoint }) }}</p>
              <h1 class="text-xl font-semibold tracking-tight text-highlighted">{{ t('wizard.title') }}</h1>
            </div>
          </div>
          <UButton
            v-if="session.wizardRerun"
            icon="i-lucide-x"
            color="neutral"
            variant="ghost"
            :aria-label="t('wizard.actions.close')"
            @click="session.finishWizard(false)"
          />
        </header>

        <WizardStartStep v-if="way === 'choice'" @fresh="way = 'fresh'" @restore="way = 'restore'" />
        <WizardRestore v-else-if="way === 'restore'" @back="way = 'choice'" @done="restored" />
        <template v-else>
          <UStepper
            v-model="current"
            :items="items"
            :linear="!session.wizardRerun"
            size="sm"
            class="mb-8"
          />

          <div class="min-h-[18rem]">
            <p class="mb-1 text-lg font-semibold text-highlighted">{{ items[index]?.title }}</p>
            <p class="mb-5 text-sm leading-6 text-muted">{{ t(`wizard.steps.${current}.lead`) }}</p>

            <WizardPasswordStep v-if="current === 'password'" @done="passwordDone" />
            <WizardPairingStep v-else-if="current === 'pairing'" />
            <WizardStorageStep v-else-if="current === 'storage'" ref="storageStep" />
            <SettingsMcpAccess v-else-if="current === 'mcp'" embedded />
            <WizardSelectionStep v-else-if="current === 'selection'" ref="selectionStep" />
            <WizardServicesStep v-else :restart-required="restartRequired" @choose-services="current = 'selection'" />
          </div>

          <USeparator class="mt-8 mb-5" />
          <footer class="flex flex-wrap items-center justify-between gap-3">
            <!-- Not merely disabled on the first step: a "Back" with nowhere to go read as an
                 offer (RD-120-48). `ms-auto` keeps the forward actions on the right without it. -->
            <UButton
              v-if="!isFirst || choiceOpen"
              icon="i-lucide-arrow-left"
              color="neutral"
              variant="ghost"
              :label="t('wizard.actions.back')"
              @click="back"
            />
            <div class="ms-auto flex flex-wrap items-center gap-2">
              <UButton
                v-if="skippable && !isLast"
                color="neutral"
                variant="ghost"
                :label="t('wizard.actions.skip')"
                :disabled="advancing"
                @click="skip"
              />
              <template v-if="isLast">
                <UButton
                  color="neutral"
                  variant="subtle"
                  :label="t('wizard.actions.finish')"
                  :loading="finishing"
                  @click="finish(false)"
                />
                <UButton
                  icon="i-lucide-footprints"
                  :label="t('wizard.actions.finish_with_tour')"
                  :loading="finishing"
                  @click="finish(true)"
                />
              </template>
              <UButton
                v-else-if="!passwordPending"
                icon="i-lucide-arrow-right"
                trailing
                :label="t('wizard.actions.continue')"
                :loading="advancing"
                :disabled="blocked"
                @click="next"
              />
            </div>
          </footer>
        </template>
      </div>
      <AppSignature />
    </section>
  </main>
</template>
