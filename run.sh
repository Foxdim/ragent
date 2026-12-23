#!/bin/sh
set -eu
export FOX_CWD="${FOX_CWD:-$PWD}"
cd "$(dirname "$0")"
if ! command -v cargo >/dev/null 2>&1; then
    if [ -x "$HOME/.ragent/bin/fox" ]; then
        exec "$HOME/.ragent/bin/fox" "$@"
    fi
    export PATH="$HOME/.cargo/bin:$PATH"
fi
exec cargo run --locked -- "$@"
