#!/bin/sh
# One-time setup: build release, link it onto PATH, enable the rebuild hooks.
set -e
cd "$(git rev-parse --show-toplevel)"
cargo build --release
mkdir -p "$HOME/.local/bin"
ln -sf "$PWD/target/release/rim" "$HOME/.local/bin/rim"
git config core.hooksPath .githooks
echo "rim -> $(readlink "$HOME/.local/bin/rim")"
echo "release rebuilds automatically after each commit/merge (log: target/release-build.log)"
