#!/usr/bin/env bash
# Install the packages needed for native builds and UEFI/QEMU validation.
# Safe by default: package installation only occurs with the explicit --apply flag.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APPLY=0
INCLUDE_DEBIAN_FIXTURE="${BOOTSTRAP_INCLUDE_DEBIAN_FIXTURE:-0}"
if [[ "$INCLUDE_DEBIAN_FIXTURE" != 0 && "$INCLUDE_DEBIAN_FIXTURE" != 1 ]]; then
    printf 'BOOTSTRAP_INCLUDE_DEBIAN_FIXTURE must be 0 or 1.\n' >&2
    exit 2
fi
INCLUDE_GRAPHICS="${BOOTSTRAP_INCLUDE_GRAPHICS:-0}"
if [[ "$INCLUDE_GRAPHICS" != 0 && "$INCLUDE_GRAPHICS" != 1 ]]; then
    printf 'BOOTSTRAP_INCLUDE_GRAPHICS must be 0 or 1.\n' >&2
    exit 2
fi
case "${1:-}" in
    "") ;;
    --apply) APPLY=1 ;;
    -h|--help)
        printf 'Usage: %s [--apply]\n' "$0"
        printf 'Without --apply, print the package commands without changing the host.\n'
        exit 0
        ;;
    *) printf 'Unknown option: %s\n' "$1" >&2; exit 2 ;;
esac

# A host that already provides every prerequisite (for example, a prepared
# CI image) needs no package changes and no root access.
# BOOTSTRAP_IGNORE_INSTALLED=1 forces the package path, for tests.
if [[ "${BOOTSTRAP_IGNORE_INSTALLED:-0}" != 1 ]] \
    && command -v make >/dev/null 2>&1 \
    && command -v python3 >/dev/null 2>&1 \
    && command -v debugfs >/dev/null 2>&1 \
    && command -v e2fsck >/dev/null 2>&1 \
    && command -v mcopy >/dev/null 2>&1 \
    && { [[ "$INCLUDE_GRAPHICS" != 1 ]] || command -v Xvfb >/dev/null 2>&1; } \
    && { [[ "$INCLUDE_DEBIAN_FIXTURE" != 1 ]] || { command -v mmdebstrap >/dev/null 2>&1 && command -v unzip >/dev/null 2>&1 && [[ -r /usr/share/keyrings/debian-archive-keyring.gpg ]]; }; } \
    && PYTHONDONTWRITEBYTECODE=1 python3 "$ROOT/tools/check_environment.py" --require-build --require-vm >/dev/null 2>&1; then
    printf 'Project Rust toolchain is already installed; no changes made.\n'
    exit 0
fi

if [[ ! -r /etc/debian_version ]] || ! command -v apt-get >/dev/null 2>&1; then
    printf 'Unsupported package environment. Install QEMU, OVMF, and LLVM lld using your distribution package manager.\n' >&2
    exit 2
fi

PACKAGES=(make qemu-system-x86 ovmf python3 e2fsprogs mtools)
if [[ "$INCLUDE_DEBIAN_FIXTURE" == 1 ]]; then
    PACKAGES+=(mmdebstrap debian-archive-keyring unzip)
fi
# The BusyBox test's graphics card draws in a window on a virtual screen.
if [[ "$INCLUDE_GRAPHICS" == 1 ]]; then
    PACKAGES+=(qemu-system-gui qemu-system-modules-opengl xvfb)
fi
if ! command -v lld-link >/dev/null 2>&1 || ! command -v ld.lld >/dev/null 2>&1; then
    PACKAGES+=(lld)
fi

printf 'Project Rust toolchain packages: %s\n' "${PACKAGES[*]}"
if (( APPLY == 0 )); then
    printf '\nNo changes made. To install after guarded package preflight, run:\n'
    printf '  sudo tools/bootstrap_toolchain.sh --apply\n'
    exit 0
fi

if (( EUID != 0 )); then
    printf 'Run with sudo: sudo %s --apply\n' "$0" >&2
    exit 2
fi

if ! command -v apt-cache >/dev/null 2>&1; then
    printf 'Missing required package-index query tool: apt-cache. No packages were installed.\n' >&2
    exit 4
fi

APT_ACQUIRE_TIMEOUT="${APT_ACQUIRE_TIMEOUT:-15}"
if [[ ! "$APT_ACQUIRE_TIMEOUT" =~ ^[1-9][0-9]*$ ]]; then
    printf 'APT_ACQUIRE_TIMEOUT must be a positive integer number of seconds. No packages were installed.\n' >&2
    exit 2
fi

printf '[1/3] Refreshing package indexes (timeout %ss, no retries)...\n' "$APT_ACQUIRE_TIMEOUT"
if ! apt-get \
    -o Acquire::Retries=0 \
    -o "Acquire::http::Timeout=$APT_ACQUIRE_TIMEOUT" \
    -o "Acquire::https::Timeout=$APT_ACQUIRE_TIMEOUT" \
    update; then
    printf 'Package-index refresh failed; no packages were installed. Check network and repository configuration, then retry.\n' >&2
    exit 3
fi

# apt-get update can return success even when every configured mirror failed
# (for example, temporary DNS failure with an empty package-list directory).
# Do not follow that misleading success with an install attempt. Require a
# nonempty candidate for every requested package before invoking apt-get.
printf '[2/3] Verifying package candidates...\n'
if ! PACKAGE_POLICY="$(apt-cache policy "${PACKAGES[@]}")"; then
    printf 'Could not query package candidates; no packages were installed.\n' >&2
    exit 4
fi
for package in "${PACKAGES[@]}"; do
    if ! awk -v package="$package" '
        $0 == package ":" { in_package = 1; next }
        in_package && /^[^[:space:]].*:/ { in_package = 0 }
        in_package && $1 == "Candidate:" && $2 != "(none)" && $2 != "" { found = 1 }
        END { exit !found }
    ' <<< "$PACKAGE_POLICY"; then
        printf 'No install candidate is available for %s; no packages were installed. Check DNS, mirror access, and apt sources, then retry.\n' "$package" >&2
        exit 4
    fi
done

printf '[3/3] Installing native-build and VM packages...\n'
apt-get install -y --no-install-recommends "${PACKAGES[@]}"
PYTHONDONTWRITEBYTECODE=1 python3 "$ROOT/tools/check_environment.py"
