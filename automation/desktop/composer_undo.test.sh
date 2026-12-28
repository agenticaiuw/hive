#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
C="$ROOT/automation/desktop/mac/Composer.swift"; Q="$ROOT/automation/desktop/mac/QuickBar.swift"
P="$ROOT/automation/desktop/mac/CalmRailPages.swift"; W="$ROOT/product-design/web/composer-inline.js"
for f in "$C" "$Q" "$P" "$W"; do
  loc="$(wc -l < "$f" | tr -d ' ')"; [ "$loc" -le 1500 ] || { echo "FAIL: $f > 1500 LOC ($loc)" >&2; exit 1; }
  echo "OK LOC: $f ($loc)"
done
grep -q 'view\.allowsUndo = true' "$C" && grep -q 'func undoManager(for view: NSTextView) -> UndoManager?' "$C"
grep -q 'func setEncodedText(_ encoded: String, recordUndo: Bool = false)' "$C" && grep -q 'func clearLiveText(recordUndo: Bool = true)' "$C"
grep -q 'func handleUndoRedoKey(_ event: NSEvent) -> Bool' "$C" && grep -q 'override func performKeyEquivalent(with event: NSEvent) -> Bool' "$C"
grep -q 'if handleUndoRedoKey(event) { return }' "$C" && grep -q 'view\.resetUndoHistory()' "$C"
grep -q 'contextKey: draftKey' "$C" && grep -q 'contextKey: draftKey' "$P"
grep -q 'tv\.handleUndoRedoKey(event)' "$Q"
! git -C "$ROOT" diff -- "$C" "$Q" "$P" "$W" | grep -E '^\+' | grep -qE 'JSONSerialization\.data\(withJSONObject:| · '
grep -q 'const editorHistoryMap = new WeakMap()' "$W" && grep -q 'runEditorHistoryStep(ed, historyDir' "$W"
echo "PASS: composer undo invariants verified"
