// Names the theme and the accent on <html> before anything is painted, so no page flashes in
// another one while the application loads. A classic script in the head: it runs first, and the
// page's content security policy allows it as a file. The same rules as src/composables/appearance.ts.
(function () {
  // The light and the dark side of what follows the operating system.
  var SIDES = {
    'system': ['light', 'dark'],
    'midnight-system': ['midnight-light', 'midnight'],
    'oled-system': ['oled-light', 'oled'],
    'sand-system': ['sand', 'sand-dark'],
    'contrast-system': ['contrast-light', 'contrast']
  }
  ;['solarized', 'nord', 'gruvbox', 'dracula', 'catppuccin', 'tokyo-night', 'everforest', 'rose-pine', 'kanagawa', 'ayu', 'slate'].forEach(function (family) {
    SIDES[family] = [family + '-light', family + '-dark']
  })
  var ACCENTS = ['design', 'signal', 'ocean', 'violet', 'forest', 'rose', 'amber']
  var root = document.documentElement

  function read(key) {
    try {
      return localStorage.getItem(key)
    } catch (_) {
      return null
    }
  }
  // What follows the operating system in the family of a name; null for a name not known.
  function follower(name) {
    return Object.keys(SIDES).filter(function (key) { return key === name || SIDES[key].indexOf(name) >= 0 })[0] || null
  }
  function theme(name) {
    return follower(name) && name
  }
  function accent(name) {
    return ACCENTS.indexOf(name) < 0 ? null : name
  }

  var chosen = read('rd-theme')
  if (chosen === null) {
    var mode = read('vueuse-color-scheme')
    chosen = mode === 'light' || mode === 'dark' ? mode : null
  }
  var served = theme(root.dataset.serverTheme) || 'system'
  // The service's theme in a brightness of this browser's own.
  var own = /^server-(system|light|dark)$/.exec(chosen)
  if (own) served = own[1] === 'system' ? follower(served) : SIDES[follower(served)][own[1] === 'dark' ? 1 : 0]
  var name = theme(chosen) || served
  if (Object.prototype.hasOwnProperty.call(SIDES, name)) {
    name = SIDES[name][matchMedia('(prefers-color-scheme: dark)').matches ? 1 : 0]
  }

  var colour = read('rd-accent')
  if (colour === null) {
    colour = read('rd-color-palette')
    if (colour === 'signal') colour = null
  }

  root.classList.remove('light', 'dark')
  root.classList.add(SIDES[follower(name)][1] === name ? 'dark' : 'light')
  root.dataset.theme = name
  root.dataset.palette = accent(colour) || accent(root.dataset.serverPalette) || 'design'
})()
