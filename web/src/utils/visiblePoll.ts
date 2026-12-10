/**
 * A poll's tick that asks nothing while the tab is hidden (RD-1560-24).
 *
 * Eight views and stores read on a timer as a safety net or to watch something move. In a tab
 * nobody looks at, every one of them kept asking — the kill switch every ten seconds on the
 * downloads view, the reconnect card every five. The timer keeps running; its first tick after
 * the tab is shown again reads as before.
 */
export function whileVisible(tick: () => unknown): () => void {
  return () => {
    if (document.visibilityState !== 'hidden') void tick()
  }
}
