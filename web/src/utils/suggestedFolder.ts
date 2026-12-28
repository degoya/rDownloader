/**
 * The folder offered for a storage location that does not exist on this machine: the service's own
 * download folder, or one below it named after the location when the backup has several.
 */
export function suggestedFolder(base: string, name: string | null): string {
  if (name === null) return base
  // What no file system refuses in a name.
  const folder = name.replace(/[<>:"/\\|?*\p{Cc}]+/gu, '-').replace(/^[\s.]+|[\s.]+$/g, '') || 'downloads'
  const separator = base.includes('\\') ? '\\' : '/'
  return base.endsWith(separator) ? `${base}${folder}` : `${base}${separator}${folder}`
}
