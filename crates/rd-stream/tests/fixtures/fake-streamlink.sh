#!/bin/sh
# Fake streamlink for tests. It records what the file `footage` two folders above the output
# holds; the file `mode` beside it says how the stream goes: live (stays open until it is
# killed) | ended | offline | offline-stdout | refused-stdout. Every output path it was given is
# added to `outputs`. The two `-stdout` modes end as the real one does while it writes the stream to
# a file: its log and its last error go to standard output, standard error stays empty.
# `--output` is a template as for the real one: `{{` and `}}` stand for one brace each, and a brace
# that stands alone ends the run.
if [ "$1" = "--version" ]; then echo "streamlink 99.0.0"; exit 0; fi
output=""
force=0
prev=""
for arg in "$@"; do
  if [ "$prev" = "--output" ]; then output="$arg"; fi
  if [ "$arg" = "--force" ]; then force=1; fi
  prev="$arg"
done
case "$(printf '%s' "$output" | sed -e 's/{{//g' -e 's/}}//g')" in
  *[{}]*) echo "ValueError: Single '}' encountered in format string" >&2; exit 1 ;;
esac
output=$(printf '%s' "$output" | sed -e 's/{{/{/g' -e 's/}}/}/g')
control=$(dirname "$(dirname "$output")")
mode=$(cat "$control/mode")
printf '%s\n' "$output" >> "$control/outputs"
if [ "$mode" = "offline" ]; then
  echo "error: No playable streams found on this URL" >&2
  exit 1
fi
if [ "$mode" = "offline-stdout" ]; then
  echo "[cli][info] Found matching plugin twitch for URL https://live.example/channel"
  echo "error: No playable streams found on this URL: https://live.example/channel"
  exit 1
fi
if [ "$mode" = "refused-stdout" ]; then
  echo "[cli][info] Opening stream: best (hls)"
  echo "[cli][error] Try 1/1: Unable to open stream (403 Client Error: Forbidden)"
  echo "error: Could not open stream <HLSStream ['hls', 'https://cdn.example/live.m3u8?token=s3cret']>, tried 1 times, exiting"
  echo "[cli][info] Closing currently open stream..."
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
