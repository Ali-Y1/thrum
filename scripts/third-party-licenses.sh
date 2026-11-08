#!/usr/bin/env bash
# Lists what a release ships: every Rust and npm production dependency, with its license.
#   scripts/third-party-licenses.sh > THIRD-PARTY.txt
set -euo pipefail
cd "$(dirname "$0")/.."
echo "# Rust"
cargo metadata --format-version 1 --locked \
  | jq -r '.packages[] | select(.source != null) | "\(.name) \(.version): \(.license // "UNKNOWN")"' \
  | sort -u
echo
echo "# npm (production)"
cd web
npm ls --omit=dev --all --parseable 2>/dev/null | tail -n +2 | while read -r dir; do
  jq -r '"\(.name) \(.version): \(.license // "UNKNOWN")"' "$dir/package.json"
done | sort -u
