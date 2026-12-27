#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LEAN_DIR="$ROOT_DIR/specs/lean"

if [[ -d "$HOME/.elan/bin" ]]; then
    export PATH="$HOME/.elan/bin:$PATH"
fi

if ! command -v lake >/dev/null 2>&1; then
    echo "error: lake (Lean 4) is required. Install via elan: https://lean-lang.org/install/" >&2
    exit 1
fi

echo "==> Lean 4: building and checking specs/lean"
(
    cd "$LEAN_DIR"
    lake build
)

echo "All Lean 4 proofs in specs/lean verified without errors."
