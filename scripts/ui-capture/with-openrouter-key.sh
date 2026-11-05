#!/bin/sh
# Export only the repository OpenRouter credential to the target app process.
set -eu

env_file=$1
shift
if [ "$#" -eq 0 ]; then
  printf '%s\n' 'with-openrouter-key: missing app command' >&2
  exit 2
fi

if ! key=$(/usr/bin/awk '
  {
    line = $0
    sub(/\r$/, "", line)
    if (line ~ /^[[:space:]]*OPENROUTER_API_KEY[[:space:]]*=/) {
      count++
      sub(/^[[:space:]]*OPENROUTER_API_KEY[[:space:]]*=/, "", line)
      if (line !~ /^[A-Za-z0-9._:-]+$/) {
        invalid = 1
      } else if (count == 1) {
        value = line
      }
    }
  }
  END {
    if (count != 1 || invalid || value == "") {
      exit 1
    }
    print value
  }
' "$env_file" 2>/dev/null); then
  printf '%s\n' 'with-openrouter-key: expected exactly one nonempty, unquoted OpenRouter key made of letters, digits, dot, underscore, colon, or hyphen' >&2
  exit 1
fi

OPENROUTER_API_KEY=$key
export OPENROUTER_API_KEY
unset key
exec "$@"
