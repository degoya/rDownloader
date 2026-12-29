// Names the theme and the accent on <html> before anything is painted, so no page flashes in
// another one while the application loads. A classic script in the head: it runs first, and the
// page's content security policy allows it as a file. The same rules as src/composables/appearance.ts.
(function () {
  var BASE = { light: 'light', dark: 'dark', midnight: 'dark', oled: 'dark', sand: 'light', contrast: 'dark' }
  // Each has a light and a dark side; under its bare name it follows the operating system.
  var FAMILIES = ['solarized', 'nord', 'gruvbox', 'dracula', 'catppuccin', 'tokyo-night', 'everforest', 'rose-pine', 'kanagawa', 'ayu', 'slate']
  FAMILIES.forEach(function (family) {
    BASE[family + '-light'] = 'light'
    BASE[family + '-dark'] = 'dark'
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
  function theme(name) {
    return name === 'system' || FAMILIES.indexOf(name) >= 0 || Object.prototype.hasOwnProperty.call(BASE, name) ? name : null
  }
  function accent(name) {
    return ACCENTS.indexOf(name) < 0 ? null : name
  }

  var chosen = read('rd-theme')
  if (chosen === null) {
    var mode = read('vueuse-color-scheme')
    chosen = mode === 'light' || mode === 'dark' ? mode : null
  }
  var name = theme(chosen) || theme(root.dataset.serverTheme) || 'system'
  if (!Object.prototype.hasOwnProperty.call(BASE, name)) {
    var side = matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
    name = name === 'system' ? side : name + '-' + side
  }

  var colour = read('rd-accent')
  if (colour === null) {
    colour = read('rd-color-palette')
    if (colour === 'signal') colour = null
  }

  root.classList.remove('light', 'dark')
  root.classList.add(BASE[name])
  root.dataset.theme = name
  root.dataset.palette = accent(colour) || accent(root.dataset.serverPalette) || 'design'
})()
