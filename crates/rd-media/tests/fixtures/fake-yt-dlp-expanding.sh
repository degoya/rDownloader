#!/bin/sh
# Fake yt-dlp for the one thing the others leave out: like the real one it replaces `$NAME` and
# `${NAME}` in `-o` once, and then its own `%(ext)s` and `%%`.
if [ "$1" = "--version" ]; then echo "2026.01.01-fake"; exit 0; fi
output=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "-o" ]; then output="$arg"; fi
  prev="$arg"
done
output=$(eval "printf '%s' \"$output\"")
target=$(printf '%s' "$output" | sed -e 's/%(ext)s$/mp4/' -e 's/%%/%/g')
printf 'video' > "$target"
echo "rdownloader-final-path:$target"
exit 0
