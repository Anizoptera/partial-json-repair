#!/bin/sh
# SPDX-License-Identifier: Apache-2.0

# GUI clients can start Git without a shell PATH. Prefer the caller's Bun when present.
if ! command -v bun >/dev/null 2>&1; then
  # A version-manager shim can itself depend on the missing PATH.
  while read -r tool version; do
    if [ "$tool" = bun ]; then
      export PATH="${PATH:-/usr/bin:/bin}:${ASDF_DATA_DIR:-$HOME/.asdf}/installs/bun/$version/bin"
      break
    fi
  done < .tool-versions
  export PATH="$PATH:${BUN_INSTALL:-$HOME/.bun}/bin:/usr/local/bin"
  command -v bun >/dev/null 2>&1 || {
    echo "Git hook requires Bun. Put the project's Bun on the Git client's PATH." >&2
    exit 127
  }
fi

# Git invokes the link by its event name from the repository root.
exec bun "scripts/${0##*/}.ts" "$@"
