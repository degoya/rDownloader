#!/bin/sh
# Fake yt-dlp for tests that need what the real one does with files that are there already: a
# finished target is "already downloaded" and answered with success, a `.part` is continued.
# The file it writes holds the page address. The file `mode` in the folder above the target's
# says how the run goes: done (default) | hang (after the first half, until it is killed) | slow
# (half a second between the halves).
if [ "$1" = "--version" ]; then echo "2026.01.01-fake"; exit 0; fi
url=""
output=""
prev=""
for arg in "$@"; do
  case "$arg" in http*) url="$arg" ;; --batch-file) url=$(cat) ;; esac
  if [ "$prev" = "-o" ]; then output="$arg"; fi
  prev="$arg"
done
target=$(printf '%s' "$output" | sed -e 's/%(ext)s$/mp4/' -e 's/%%/%/g')
mode=$(cat "$(dirname "$(dirname "$target")")/mode" 2>/dev/null)
if [ -f "$target" ]; then
  echo "[download] $target has already been downloaded"
  echo "rdownloader-final-path:$target"
  exit 0
fi
echo "[download] Destination: $target"
if [ ! -f "$target.part" ]; then printf 'first half of %s\n' "$url" > "$target.part"; fi
echo "[download]  50.0% of  100.00KiB at 1.00MiB/s ETA 00:01"
if [ "$mode" = "hang" ]; then exec sleep 60; fi
if [ "$mode" = "slow" ]; then sleep 0.5; fi
printf 'second half of %s\n' "$url" >> "$target.part"
echo "[download] 100% of 100.00KiB in 00:00"
mv "$target.part" "$target"
echo "rdownloader-final-path:$target"
exit 0
