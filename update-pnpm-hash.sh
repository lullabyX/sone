#!/usr/bin/env bash
# Recompute pnpmDeps.hash in nix/package.nix after pnpm-lock.yaml or pnpm changes.
set -euo pipefail
cd "$(dirname "$0")"

file=nix/package.nix

# Find the first `hash = "` line after the word pnpmDeps.
line=$(awk '/pnpmDeps/ {f=1} f && /hash *= *"/ {print NR; exit}' "$file")
if [ -z "$line" ]; then
  echo "Could not find the pnpmDeps hash in $file" >&2
  exit 1
fi

cp "$file" "$file.bak"
sed -i "${line}s|hash *= *\"[^\"]*\"|hash = \"\"|" "$file"

echo "Building to get the new hash :3 ..."
out=$(nix build .#sone --no-link 2>&1 || true)
new=$(printf '%s\n' "$out" | grep -o 'got: *sha256-[A-Za-z0-9+/=]*' | head -1 | sed 's/got: *//')

if [ -z "$new" ]; then
  mv "$file.bak" "$file"
  echo "Could not find a new hash in the build output. Restored $file. Last lines:" >&2
  printf '%s\n' "$out" | tail -25 >&2
  exit 1
fi

sed -i "${line}s|hash *= *\"\"|hash = \"${new}\"|" "$file"
rm "$file.bak"
echo "Updated pnpmDeps hash to: $new"
echo "Hopefully that worked :3"