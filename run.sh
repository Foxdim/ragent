#!/bin/sh
set -eu
export RAGENT_CWD="${RAGENT_CWD:-$PWD}"
cd "$(dirname "$0")"
if ! command -v cargo >/dev/null 2>&1; then
    if [ -x "$HOME/.ragent/bin/ragent" ]; then
        exec "$HOME/.ragent/bin/ragent" "$@"
    fi
    export PATH="$HOME/.cargo/bin:$PATH"
fi
exec cargo run --locked -- "$@"
