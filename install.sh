#!/bin/sh
set -eu
cd "$(dirname "$0")"
umask 077
root="$HOME/.ragent"
export PATH="$HOME/.cargo/bin:$root/node/bin:$PATH"
package_only=false
for arg in "$@"; do
    [ "$arg" = "--package-only" ] && package_only=true
done
if [ "$package_only" != true ]; then
    if ! command -v cc >/dev/null; then
        echo 'C linker required: install build-essential (Linux) or Xcode Command Line Tools (macOS).' >&2
        exit 1
    fi
    if ! command -v cargo >/dev/null; then
        temp=$(mktemp)
        curl -fsSL --proto '=https' --tlsv1.2 https://sh.rustup.rs -o "$temp"
        sh "$temp" -y --profile minimal --no-modify-path
        rm -f "$temp"
    fi
fi
if ! node -e 'const [m,n]=process.versions.node.split(".").map(Number); process.exit(m < 22 || (m === 22 && n < 13) || (m === 23 && n < 4) ? 1 : 0)' 2>/dev/null || ! command -v npm >/dev/null; then
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) platform=linux-x64; hash=dde10a3a9dc4b3a942ecd0aef322dd9ed3ad869eebe7988cfba8101efd6ea937 ;;
        Linux-aarch64) platform=linux-arm64; hash=b6f6681e3560e4d61ffbcd6686e25640624276f4b6b28015647bbeee0fb9a5a8 ;;
        Darwin-arm64) platform=darwin-arm64; hash=a729e07b7a04780eaf657544ab0a6d6c25a64a06f835cbc4caf50d9fe4126e14 ;;
        Darwin-x86_64) platform=darwin-x64; hash=584e8ea7a28ae61bd74d550c23883026b6febf7c0def35588a0ff62128875272 ;;
        *) echo 'Install Node.js 22.13+ and npm first.' >&2; exit 1 ;;
    esac
    mkdir -p "$root/node"
    archive="$root/node.tar.gz"
    curl -fSL --proto '=https' "https://nodejs.org/dist/v24.24.0/node-v24.24.0-$platform.tar.gz" -o "$archive"
    if command -v sha256sum >/dev/null; then digest=$(sha256sum "$archive"); else digest=$(shasum -a 256 "$archive"); fi
    [ "${digest%% *}" = "$hash" ] || { echo 'Node.js checksum failed' >&2; exit 1; }
    tar xzf "$archive" -C "$root/node" --strip-components=1
    rm -f "$archive"
    export PATH="$root/node/bin:$PATH"
fi
exec node install.mjs "$@"
