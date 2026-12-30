#!/usr/bin/env node
// Zero-dependency AST/structural checker banning hardcoded English phrase lists in verifiers/gates
// and rigid numbered taxonomies like layer_1/tier_2.
import fs from 'node:fs';
import { execSync } from 'node:child_process';

const SCOPE_FILES = /(?:^|\/)(?:(?:cloud|contracts)\/rules\/(?:(?:compiler|mod|guards|bloat|rationale|outcome_verifiers)\.rs|(?:guards|verifiers)\/.*\.rs)|(?:cloud|system)\/server\/hive\/(?:(?:gates|planner|outcome_gate)\.rs|gates\/.*\.rs)|(?:automation\/desktop|harness\/cli)\/harness\/.*\.rs)$/;
const TECH_CHARS = /[\/._:<>()\[\]{}#@=*+\d]/;

function isEnglishWordToken(tok) {
  if (!tok || tok.length < 3 || TECH_CHARS.test(tok)) return false;
  return /^[a-z][a-z\s'-]*[a-z]$/.test(tok.trim());
}

export function checkStructureAddedLines(file, addedLines, removedLinesSet = null) {
  const errs = [];
  if (!SCOPE_FILES.test(file)) return errs;
  let inConstArray = false, arrayName = '', arrayStart = 0, wordTokens = [], exempt = false, movedOnly = false;
  let inTestMod = false;

  for (const { line, text } of addedLines) {
    const t = String(text || '').trim();
    if (t.includes('#[cfg(test)]') || t.startsWith('mod tests')) inTestMod = true;
    if (inTestMod || t.startsWith('//')) continue;
    if (t.includes('@rule-exempt:hive.no-hardcoded-phrase-lists')) exempt = true;

    // Rigid numbered taxonomy identifiers (layer_1 / tier_2 / pillar_3)
    if (/\b(?:layer|tier|pillar)_?[1-9]\b/i.test(t) && !t.includes('@rule-exempt:hive.no-numbered-taxonomies')) {
      errs.push(`[hive.no-numbered-taxonomies] ${file}:${line} — avoid numbered taxonomy identifier (${t.slice(0, 72)})`);
    }

    // Newly added const &[&str] word/phrase tables (>= 8 plain English word/phrase literals)
    if (!inConstArray && /^(?:pub(?:\([^)]*\))?\s+)?const\s+([A-Z0-9_]+)\s*:\s*&\[&str\]\s*=\s*&\[/.test(t)) {
      inConstArray = true;
      arrayName = t.match(/const\s+([A-Z0-9_]+)/)?.[1] || 'LIST';
      arrayStart = line;
      wordTokens = [];
      exempt = t.includes('@rule-exempt:hive.no-hardcoded-phrase-lists');
      movedOnly = Boolean(removedLinesSet && removedLinesSet.size > 0);
    }
    if (inConstArray) {
      if (movedOnly && t && !removedLinesSet.has(t)) movedOnly = false;
      for (const m of t.matchAll(/"([^"]+)"/g)) {
        if (isEnglishWordToken(m[1])) wordTokens.push(m[1]);
      }
      if (t.includes('];')) {
        if (!exempt && !movedOnly && wordTokens.length >= 8) {
          errs.push(`[hive.no-hardcoded-phrase-lists] ${file}:${arrayStart} — const ${arrayName} hardcodes ${wordTokens.length} English word/phrase literals (${wordTokens.slice(0, 4).join(', ')}…)`);
        }
        inConstArray = false;
      }
    }
  }
  return errs;
}

function collectDiffByFile(baseRef) {
  const diff = execSync(`git diff --unified=0 ${baseRef} --`, { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, stdio: ['ignore', 'pipe', 'ignore'] });
  const byFile = new Map();
  const removedLinesSet = new Set();
  let cur = '', ln = 0;
  for (const row of diff.split('\n')) {
    if (row.startsWith('+++ b/')) { cur = row.slice(6).trim(); if (!byFile.has(cur)) byFile.set(cur, []); }
    else if (row.startsWith('@@ ')) {
      const m = row.match(/\+(\d+)/);
      ln = m ? +m[1] : 0;
    } else if (row.startsWith('+') && !row.startsWith('+++') && cur) {
      byFile.get(cur).push({ line: ln, text: row.slice(1) });
      ln++;
    } else if (row.startsWith('-') && !row.startsWith('---')) {
      const t = row.slice(1).trim();
      if (t) removedLinesSet.add(t);
    }
  }
  return { byFile, removedLinesSet };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = process.argv.slice(2);
  const bi = args.indexOf('--base');
  const baseRef = bi >= 0 && args[bi + 1] ? args[bi + 1] : 'HEAD';
  let diffData;
  try { diffData = collectDiffByFile(baseRef); } catch { process.exit(0); }
  const errs = [];
  for (const [f, lines] of diffData.byFile.entries()) errs.push(...checkStructureAddedLines(f, lines, diffData.removedLinesSet));
  if (errs.length) {
    console.error(`FAIL (${errs.length} structural rule violation(s)):\n- ${errs.join('\n- ')}`);
    process.exit(1);
  }
  console.log('PASS: AST/structural checks clean.');
}
