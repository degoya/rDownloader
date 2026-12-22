#!/bin/sh
# Fake streamlink for tests. It records what the file `footage` two folders above the output
# holds; the file `mode` beside it says how the stream goes: live (stays open until it is
# killed) | ended | offline. Every output path it was given is added to `outputs`.
if [ "$1" = "--version" ]; then echo "streamlink 99.0.0"; exit 0; fi
output=""
force=0
prev=""
for arg in "$@"; do
  if [ "$prev" = "--output" ]; then output="$arg"; fi
  if [ "$arg" = "--force" ]; then force=1; fi
  prev="$arg"
done
control=$(dirname "$(dirname "$output")")
mode=$(cat "$control/mode")
printf '%s\n' "$output" >> "$control/outputs"
if [ "$mode" = "offline" ]; then
  echo "error: No playable streams found on this URL" >&2
  exit 1
fi
# As the real one (8.2.0 and later) with no terminal to ask on.
if [ -f "$output" ] && [ "$force" = "0" ]; then
  echo "File $output already exists, use --force to overwrite it or --skip this prompt" >&2
  exit 1
fi
cat "$control/footage" > "$output"
if [ "$mode" = "live" ]; then exec sleep 60; fi
exit 0
