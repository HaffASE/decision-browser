#!/bin/sh
# Rebuild a temporary source snapshot. Never apply either patch to a checkout.
set -eu
ref=$(CDPATH='' cd "$(dirname "$0")" && pwd)
root=$(git -C "$ref" rev-parse --show-toplevel)
base=264ddf25f2147e276356045b6020443bfe58de18
tmp=$(mktemp -d "${TMPDIR:-/tmp}/decision-forms.XXXXXXXX")
printf 'Isolated source directory: %s\n' "$tmp"
git -C "$root" archive --output="$tmp/base.tar" "$base" Cargo.toml Cargo.lock assets contracts examples fixtures skills src
cd "$tmp"
tar -xf base.tar
git apply --no-index --whitespace=error "$ref/baseline.patch"
shasum -a 256 -c "$ref/baseline.sha256"
git apply --no-index --whitespace=error "$ref/experiment.patch"
shasum -a 256 -c "$ref/source.sha256"
