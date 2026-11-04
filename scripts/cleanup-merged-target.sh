#!/bin/bash
set -euo pipefail

if [[ $# != 2 || ! $2 =~ ^\.hull-target-[A-Za-z0-9._-]+$ ]]; then
  echo "Usage: $0 <merged-pr-number> <.hull-target-suffix>" >&2
  exit 2
fi
pr=$1
target_name=$2
case "$target_name" in
  .hull-target-dev|.hull-target-staging|.hull-target-runner-2)
    echo "Refusing to remove protected target: $target_name" >&2
    exit 1 ;;
esac
target="$HOME/$target_name"
permanent_target="${HULL_PERMANENT_TARGET:-${CARGO_TARGET_DIR:-$HOME/.hull-target}}"
[[ $permanent_target = /* ]] || permanent_target="$PWD/$permanent_target"
if [[ $target == "$permanent_target" || ( -e $target && -e $permanent_target && $target -ef $permanent_target ) ]]; then
  echo "Refusing to remove this seat's permanent target: $target_name" >&2
  exit 1
fi
[[ $(gh pr view "$pr" --json state --jq .state) == MERGED ]] || {
  echo "PR $pr is not merged; target was kept" >&2
  exit 1
}
if [[ -L $target ]]; then
  echo "Refusing to remove symlink target: $target" >&2
  exit 1
fi
if [[ -d $target ]]; then
  rm -rf -- "$target"
  echo "Removed $target after PR $pr merged"
fi
