#!/bin/sh
set -eu

REPO="Sixeight/rui"
BIN_NAME="rui"
INSTALL_DIR="${RUI_INSTALL_DIR:-${HOME}/.local/bin}"
VERSION="${RUI_VERSION:-latest}"

need_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Error: required command '$1' not found" >&2
    exit 1
  fi
}

need_cmd curl
need_cmd tar

OS=$(uname -s)
ARCH=$(uname -m)

case "$OS" in
  Darwin)
    case "$ARCH" in
      arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
      *)
        echo "Error: prebuilt macOS binaries are only provided for Apple Silicon (arm64); got '$ARCH'. Build from source instead." >&2
        exit 1
        ;;
    esac
    ;;
  Linux)
    case "$ARCH" in
      x86_64|amd64)  TARGET="x86_64-unknown-linux-gnu" ;;
      aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
      *)
        echo "Error: unsupported Linux architecture: $ARCH" >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo "Error: unsupported OS: $OS (rui supports macOS and Linux)" >&2
    exit 1
    ;;
esac

ARCHIVE="${BIN_NAME}-${TARGET}.tar.gz"
CHECKSUM="${BIN_NAME}-${TARGET}.sha256"

if [ "$VERSION" = "latest" ]; then
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
else
  case "$VERSION" in
    v*) TAG="$VERSION" ;;
    *)  TAG="v${VERSION}" ;;
  esac
  BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
fi

WORK_DIR=$(mktemp -d)
cleanup() {
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT INT TERM

echo "Downloading ${ARCHIVE} from ${BASE_URL}..."
curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "${WORK_DIR}/${ARCHIVE}"
curl -fsSL "${BASE_URL}/${CHECKSUM}" -o "${WORK_DIR}/${CHECKSUM}"

EXPECTED_SHA=$(awk '{print $1}' "${WORK_DIR}/${CHECKSUM}")
if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL_SHA=$(sha256sum "${WORK_DIR}/${ARCHIVE}" | awk '{print $1}')
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL_SHA=$(shasum -a 256 "${WORK_DIR}/${ARCHIVE}" | awk '{print $1}')
else
  echo "Error: neither sha256sum nor shasum found to verify download" >&2
  exit 1
fi

if [ "$EXPECTED_SHA" != "$ACTUAL_SHA" ]; then
  echo "Error: SHA-256 checksum mismatch for ${ARCHIVE}" >&2
  echo "  expected: ${EXPECTED_SHA}" >&2
  echo "  actual:   ${ACTUAL_SHA}" >&2
  exit 1
fi

tar -xzf "${WORK_DIR}/${ARCHIVE}" -C "${WORK_DIR}"
BIN_PATH=$(find "${WORK_DIR}" -maxdepth 2 -type f -name "${BIN_NAME}" | head -n 1)
if [ -z "$BIN_PATH" ]; then
  echo "Error: could not locate '${BIN_NAME}' inside archive" >&2
  exit 1
fi

mkdir -p "$INSTALL_DIR"
install -m 755 "$BIN_PATH" "${INSTALL_DIR}/${BIN_NAME}"

echo "Installed ${BIN_NAME} to ${INSTALL_DIR}/${BIN_NAME}"
"${INSTALL_DIR}/${BIN_NAME}" --version

case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    echo ""
    echo "Note: ${INSTALL_DIR} is not in your PATH. Add it with:"
    echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac
