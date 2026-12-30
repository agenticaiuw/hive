#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
Q="$ROOT/automation/desktop/mac/QuickBar.swift"
W="$ROOT/product-design/app/src/components/composer/BottomDockComposer.svelte"
H="$ROOT/product-design/app/src/lib/utils/inline-quotes.ts"
for f in "$Q" "$W" "$H"; do
  loc="$(wc -l < "$f" | tr -d ' ')"; [ "$loc" -le 1500 ] || { echo "FAIL: $f > 1500 LOC ($loc)" >&2; exit 1; }
  echo "OK LOC: $f ($loc)"
done
grep -q 'tv\.allowsUndo = true' "$Q"
grep -q 'func handleUndoRedoKey(_ event: NSEvent) -> Bool' "$Q"
grep -q 'override func performKeyEquivalent(with event: NSEvent) -> Bool' "$Q"
grep -q 'if handleUndoRedoKey(event) { return }' "$Q"
! git -C "$ROOT" diff -- "$Q" "$W" "$H" | grep -E '^\+' | grep -qE 'JSONSerialization\.data\(withJSONObject:| · '
grep -q 'createEditorHistory()' "$W" && grep -q 'history\.undo()' "$W" && grep -q 'history\.redo()' "$W" && grep -q 'export function createEditorHistory(' "$H"
echo "PASS: composer undo invariants verified"
