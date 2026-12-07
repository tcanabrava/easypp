#!/bin/bash
# Apply Lmod's shell output and return the resulting exported environment.
changes=$("$1" bash "${@:2}") || exit
eval "$changes" >&2 || exit
command -p env -0
