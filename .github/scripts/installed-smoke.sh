#!/usr/bin/env bash
set -euo pipefail

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
workspace=$(mktemp -d)
trap 'rm -rf -- "$workspace"' EXIT

case "${1-}" in
    student)
        cd "$workspace"
        easypp --version
        easypp new hello
        cd hello
        easypp doctor
        output=$(easypp run)
        printf '%s\n' "$output"
        grep -Fxq 'Hello, world!' <<<"$output"
        results=$(easypp test 2>&1) || { printf '%s\n' "$results" >&2; exit 1; }
        printf '%s\n' "$results"
        grep -Fq '1 passed; 0 failed' <<<"$results"
        ;;
    conan)
        cp -R "$repo/examples/conan-json" "$workspace/conan-json"
        cd "$workspace/conan-json"
        output=$(easypp run --release)
        printf '%s\n' "$output"
        grep -Fq '"project": "easypp"' <<<"$output"
        results=$(easypp test --release 2>&1) || { printf '%s\n' "$results" >&2; exit 1; }
        printf '%s\n' "$results"
        grep -Fq '1 passed; 0 failed' <<<"$results"
        providers=$(easypp info --release)
        printf '%s\n' "$providers"
        for package in zlib nlohmann_json gtest_main; do
            grep -Fq "$package (Conan)" <<<"$providers"
        done
        ;;
    *)
        printf 'Usage: %s student|conan\n' "$0" >&2
        exit 2
        ;;
esac
