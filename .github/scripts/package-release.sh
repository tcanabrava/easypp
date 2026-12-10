#!/usr/bin/env bash
set -euo pipefail

if (( $# < 2 || $# > 3 )); then
    printf 'Usage: %s <easypp-binary> <output-directory> [expected-tag]\n' "$0" >&2
    exit 2
fi

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
binary=$(realpath -- "$1")
output=$2
tag=${3-}
export LC_ALL=C

header=$(readelf --file-header -- "$binary")
segments=$(readelf --program-headers --wide -- "$binary")
dynamic=$(readelf --dynamic -- "$binary")
if [[ $header != *"Advanced Micro Devices X86-64"* ||
      $segments == *INTERP* || $dynamic == *'(NEEDED)'* ]]; then
    printf 'Expected a statically linked Linux x86-64 executable: %s\n' "$binary" >&2
    exit 1
fi

identity=$("$binary" --version)
if [[ $identity =~ ^easypp\ ([0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?)$ ]]; then
    version=${BASH_REMATCH[1]}
else
    printf 'Unexpected easypp version output: %s\n' "$identity" >&2
    exit 1
fi
if [[ -n $tag && $tag != "v$version" ]]; then
    printf 'Tag %s does not match the binary version v%s\n' "$tag" "$version" >&2
    exit 1
fi

epoch=${SOURCE_DATE_EPOCH:-$(git -C "$repo" log -1 --format=%ct)}
name="easypp-$version-linux-x86_64"
archive="$name.tar.gz"
workspace=$(mktemp -d)
trap 'rm -rf -- "$workspace"' EXIT

install -Dm755 "$binary" "$workspace/$name/bin/easypp"
install -Dm644 "$repo/LICENSE" "$workspace/$name/share/licenses/easypp/LICENSE"
tar -C "$workspace" --sort=name --mtime="@$epoch" --numeric-owner --owner=0 --group=0 -cf - "$name" |
    gzip -n > "$workspace/$archive"
(
    cd -- "$workspace"
    sha256sum "$archive" > "$archive.sha256"
)

mkdir -p -- "$output"
install -m644 -- "$workspace/$archive" "$workspace/$archive.sha256" "$output"
printf '%s\n' "$archive"
