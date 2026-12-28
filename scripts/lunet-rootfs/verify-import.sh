#!/usr/bin/env bash
# Compare the whole archive with the Steam image pin, or with an explicit trusted digest.
set -euo pipefail

usage() {
    echo "Usage: bash $0 BUNDLE [EXPECTED_SHA256]"
}
if [[ $# == 1 && ($1 == -h || $1 == --help) ]]; then
    usage
    exit 0
fi
if (( $# < 1 || $# > 2 )); then
    usage >&2
    exit 2
fi

bundle=$1
if [[ ! -f "$bundle" ]]; then
    echo "Image not found: $bundle" >&2
    exit 1
fi
if (( $# == 2 )); then
    expected=$2
else
    repo=$(cd "$(dirname "$0")/../.." && pwd)
    source_file="$repo/apps/lunet/app/src/main/java/com/langame/lunet/GuestRuntimeFiles.kt"
    expected=$(sed -nE 's/^[[:space:]]*const val STEAMOS_BUNDLE_SHA256[^=]*=[[:space:]]*"([0-9a-fA-F]{64})".*/\1/p' "$source_file")
fi
if [[ ! "$expected" =~ ^[0-9a-fA-F]{64}$ ]]; then
    echo "Expected one SHA-256 digest (64 hexadecimal characters)." >&2
    exit 1
fi

if command -v sha256sum >/dev/null; then
    result=$(sha256sum < "$bundle")
else
    result=$(shasum -a 256 < "$bundle")
fi
actual=${result%% *}
if [[ "$actual" != "$(printf '%s' "$expected" | tr A-F a-f)" ]]; then
    echo "DigestMismatch: expected $expected, got $actual" >&2
    exit 1
fi
printf '%s  %s\n' "$actual" "$bundle"
