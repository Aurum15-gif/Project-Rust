#!/usr/bin/env bash
# Make the file system with the system of the PC: Debian with the settings in system/ and Firefox.
# The desktop itself is not in it, so that this file can be kept while the desktop changes.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/tools/debian_system.sh"
prepare
trap 'rm -rf "$WORK"' EXIT
make_root
make_image "$CACHE/system.img" 4G PROJECT-RUST
