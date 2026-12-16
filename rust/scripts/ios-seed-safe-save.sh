#!/usr/bin/env bash
# iPad lane J (ENG-9449): the large made-up Markdown file SafeSaveJTests saves
# from outside Markie, kept clean in "On My iPad"/Lane J. Each test copies it
# to safe-save.md beside it. Used by ios-uitest-safe-save.sh and ios-uitest-all.sh.
#   scripts/ios-seed-safe-save.sh <the Files app's local storage>
# Prints the clean file's path.
set -euo pipefail
mkdir -p "$1/Lane J"
ORIGINAL="$1/Lane J/.safe-save-original.md"
{
  printf '# Saved from outside Markie\n\nThis file lives in On My iPad, outside the app.\n\n'
  for i in $(seq 1 3000); do
    printf 'Paragraph %d of made-up text, long enough that writing it takes a moment.\n\n' "$i"
  done
  printf 'The last line of the outside file.\n'
} > "$ORIGINAL"
echo "$ORIGINAL"
