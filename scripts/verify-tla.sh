#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TLA_DIR="$ROOT_DIR/specs/tla"
TLA_VERSION="${TLA2TOOLS_VERSION:-v1.8.0}"
CACHE_ROOT="${XDG_CACHE_HOME:-$HOME/.cache}/rui/tools"
JAR_PATH="${TLA2TOOLS_JAR:-$CACHE_ROOT/tla2tools-${TLA_VERSION}.jar}"
DOWNLOAD_URL="https://github.com/tlaplus/tlaplus/releases/download/${TLA_VERSION}/tla2tools.jar"

if ! command -v java >/dev/null 2>&1; then
    echo "error: java is required to run TLC (install Temurin 21+ or set PATH)" >&2
    exit 1
fi

if [[ ! -f "$JAR_PATH" ]]; then
    mkdir -p "$(dirname "$JAR_PATH")"
    tmp_jar="${JAR_PATH}.tmp.$$"
    echo "Downloading tla2tools.jar (${TLA_VERSION}) to ${JAR_PATH}..."
    curl -fsSL "$DOWNLOAD_URL" -o "$tmp_jar"
    mv "$tmp_jar" "$JAR_PATH"
fi

declare -a specs=()
if [[ $# -gt 0 ]]; then
    for arg in "$@"; do
        if [[ -f "$arg" ]]; then
            specs+=("$arg")
        elif [[ -f "$TLA_DIR/$arg" ]]; then
            specs+=("$TLA_DIR/$arg")
        elif [[ -f "$TLA_DIR/${arg}.tla" ]]; then
            specs+=("$TLA_DIR/${arg}.tla")
        else
            echo "error: TLA+ spec not found: $arg" >&2
            exit 1
        fi
    done
else
    while IFS= read -r spec; do
        specs+=("$spec")
    done < <(find "$TLA_DIR" -maxdepth 1 -name '*.tla' | sort)
fi

if [[ ${#specs[@]} -eq 0 ]]; then
    echo "error: no .tla specs found in $TLA_DIR" >&2
    exit 1
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

for spec in "${specs[@]}"; do
    base="$(basename "$spec" .tla)"
    cfg="${spec%.tla}.cfg"
    if [[ ! -f "$cfg" ]]; then
        echo "error: missing config file for $spec ($cfg)" >&2
        exit 1
    fi
    meta_dir="$WORK_DIR/$base"
    mkdir -p "$meta_dir"
    echo "==> TLC: ${base}"
    (
        cd "$meta_dir"
        java -XX:+UseParallelGC -cp "$JAR_PATH" tlc2.TLC \
            -deadlock \
            -workers auto \
            -cleanup \
            -metadir "$meta_dir" \
            -config "$cfg" \
            "$spec"
    )
done

echo "All ${#specs[@]} TLA+ specifications passed TLC."
