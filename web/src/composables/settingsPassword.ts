import { ref } from 'vue'

/**
 * The administrator password typed on the settings page for a change that takes it (RD-1750-06):
 * the card that asks for it fills it, the save sends it beside the changed fields. No part of the
 * document, so it is never compared, kept or shown as an unsaved change.
 */
export const settingsPassword = ref('')

/** Whether the stored document has the sign-in switched off: only switching it off takes the password. */
export const signInStoredOff = ref(false)
