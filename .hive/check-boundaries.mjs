#!/usr/bin/env node
// Zero-dependency architecture boundary checker for Hive's 4-team workspace.
// Usage: node .hive/check-boundaries.mjs [--root <dir>] [--skip-cargo] [--json] [--strict]
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const ALLOWED_TEAM_DEPS = {
  contracts: new Set(['contracts']),
  system: new Set(['contracts', 'system']),
  harness: new Set(['contracts', 'harness']),
  apps: new Set(['contracts', 'apps']),
};

export const TRACKED_CRATE_EDGES = new Map([
  ['hive-server -> hive-phone', 'Phase 4: move phone wire/link protocol types into hive-protocol'],
]);

// Ratchet-locked Phase 2 debt allowlist for cloud/server/ (may only shrink to 0; any NEW edge fails).
export const TRACKED_SERVER_EDGES = new Set([
  ...Object.entries({
    'db/approvals.rs': ['api', 'hive'], 'db/builtin_apps.rs': ['api', 'edge', 'hive'],
    'db/ops.rs': ['api', 'edge', 'hive', 'vm'], 'db/settings_catalog.rs': ['edge', 'hive', 'mdm'],
    'mdm/mod.rs': ['hive'], 'edge.rs': ['api'], 'vitals.rs': ['api'], 'vm.rs': ['api'],
  }).flatMap(([f, ds]) => ds.map(d => `${f} -> ${d}`)),
  ...['brief', 'catchup_view', 'embeddings', 'kb_view', 'manager', 'manager_autopsy', 'memory', 'mod', 'outcome_diff', 'project_rename', 'rule_proposals', 'rule_triage', 'rules_ops', 'setup', 'timing_analytics', 'voice_tts'].map(f => `db/${f}.rs -> hive`),
  ...['mod', 'model_routing', 'project_lead', 'router', 'runner', 'scheduler', 'session_naming', 'tool_helpers', 'tool_one_way', 'tools', 'verifier'].map(f => `hive/${f}.rs -> api`),
]);

const SERVER_LAYERS = new Set(['api', 'cred', 'db', 'edge', 'hive', 'mdm', 'vitals', 'vm', 'http', 'pairing', 'util', 'domain', 'routing', 'verifier', 'scheduler', 'runtime']);
const ROOT_ALIASES = { memory: 'db', ops: 'db', tools: 'hive', planner: 'hive', random: 'api', setup: 'vm', migrate: 'vm' };
const DB_FORBIDDEN = new Set(['api', 'hive', 'edge', 'mdm', 'vm', 'vitals', 'cred', 'http', 'pairing', 'scheduler', 'routing', 'verifier', 'runtime']);
const MDM_FORBIDDEN = new Set(['api', 'hive', 'scheduler']);
const TEST_RS_RE = /(?:^|\/)(?:tests?(?:_[^/]*)?|[^/]+_tests?)\.rs$/;
const RUST_MASK_RE = /\/\/[^\n]*|\/\*[\s\S]*?\*\/|(?<!\w)b?r(#*)"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\.|[^'\\\n])'/g;

function walkFiles(dir, exts) {
  if (!fs.existsSync(dir) || !fs.statSync(dir).isDirectory()) return [];
  return fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name)).flatMap(d => {
    if (d.isDirectory() && ['node_modules', 'dist', 'target'].includes(d.name)) return [];
    const p = path.join(dir, d.name);
    return d.isDirectory() ? walkFiles(p, exts) : exts.some(e => d.name.endsWith(e)) ? [p] : [];
  });
}

function classifyCrateTeam(name, manifestRel) {
  const m = String(manifestRel || '').replace(/\\/g, '/');
  if (m.startsWith('contracts/') || m === 'cloud/Cargo.toml' || ['hive-protocol', 'hive-contracts', 'hive-rules'].includes(name)) return 'contracts';
  if (m.startsWith('system/') || m.startsWith('cloud/server/') || m.startsWith('cloud/builder/') || ['hive-server', 'hive-builder'].includes(name)) return 'system';
  if (m.startsWith('harness/') || m.startsWith('automation/') || ['hive', 'hive-phone', 'hive-phone-launcher'].includes(name)) return 'harness';
  return (m.startsWith('apps/') || m.startsWith('product-design/')) ? 'apps' : 'unknown';
}

export function checkWorkspaceCrates(root, { strict = false, metadata = null } = {}) {
  const violations = [], tracked = [];
  const meta = metadata || JSON.parse(execFileSync('cargo', ['metadata', '--no-deps', '--format-version', '1'], { cwd: root, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'] }));
  const byId = new Map((meta.packages || []).map(p => [p.id, p]));
  const ws = new Map((meta.workspace_members || []).map(id => byId.get(id)).filter(Boolean).map(pkg => [pkg.name, { pkg, team: classifyCrateTeam(pkg.name, path.relative(root, pkg.manifest_path || '')) }]));
  for (const [src, info] of [...ws.entries()].sort((a, b) => a[0].localeCompare(b[0]))) {
    const allowed = ALLOWED_TEAM_DEPS[info.team], seen = new Set();
    for (const dep of info.pkg.dependencies || []) {
      const dst = ws.get(dep.name);
      if (!dst || seen.has(dep.name) || dep.kind === 'dev') continue;
      seen.add(dep.name);
      if (allowed && !allowed.has(dst.team)) {
        const edge = `${src} -> ${dep.name}`, note = TRACKED_CRATE_EDGES.get(edge);
        const msg = `[boundaries.crates] ${edge} (${info.team} -> ${dst.team} forbidden)${note ? ` — ${note}` : ''}`;
        if (note && !strict) tracked.push(msg); else violations.push(msg);
      }
    }
  }
  return { violations, tracked };
}

function stripCfgTest(masked) {
  let out = '', last = 0;
  for (const m of masked.matchAll(/#\[\s*cfg\s*\(\s*test\s*\)\s*\]/g)) {
    if (m.index < last) continue;
    out += masked.slice(last, m.index);
    let j = m.index + m[0].length, n = masked.length;
    while (j < n) {
      while (j < n && /\s/.test(masked[j])) j++;
      if (masked[j] === '#' && masked[j + 1] === '[') for (let d = 0; j < n; j++) { if (masked[j] === '[') d++; else if (masked[j] === ']' && --d === 0) { j++; break; } }
      else break;
    }
    for (let d = 0, braced = false; j < n; j++) {
      if (masked[j] === '{') { d++; braced = true; }
      else if (masked[j] === '}' && --d === 0 && braced) { j++; break; }
      else if (masked[j] === ';' && d === 0) { j++; break; }
    }
    last = j;
  }
  return out + masked.slice(last);
}

function extractCrateRefs(code) {
  const targets = new Set([...code.matchAll(/\bcrate::([a-zA-Z_]\w*)\b/g)].map(m => m[1]));
  for (const m of code.matchAll(/\bcrate::\{/g)) {
    let i = m.index + m[0].length, d = 1, buf = '';
    const parts = [];
    while (i < code.length && d > 0) {
      const ch = code[i++];
      if (ch === '{') { d++; buf += ch; }
      else if (ch === '}') { if (--d === 0) { if (buf.trim()) parts.push(buf.trim()); } else buf += ch; }
      else if (ch === ',' && d === 1) { if (buf.trim()) parts.push(buf.trim()); buf = ''; }
      else buf += ch;
    }
    for (const p of parts) { const id = p.match(/^([a-zA-Z_]\w*)/); if (id) targets.add(id[1]); }
  }
  return [...targets];
}

function isForbiddenServerEdge(src, dst) {
  if (src === dst || !SERVER_LAYERS.has(dst)) return false;
  if (src === 'util' || src === 'domain') return true;
  if (src === 'db') return DB_FORBIDDEN.has(dst);
  if (src === 'mdm') return MDM_FORBIDDEN.has(dst);
  return src !== 'api' && src !== 'lib' && src !== 'main' && dst === 'api';
}

export function checkServerLayerDag(root, { strict = false, allowlist = TRACKED_SERVER_EDGES } = {}) {
  const serverDir = fs.existsSync(path.join(root, 'system', 'server')) ? path.join(root, 'system', 'server') : path.join(root, 'cloud', 'server');
  const violations = [], tracked = [], seenTracked = new Set();
  for (const abs of walkFiles(serverDir, ['.rs'])) {
    const rel = path.relative(serverDir, abs).replace(/\\/g, '/');
    if (rel.startsWith('tests/') || rel === 'build.rs' || TEST_RS_RE.test(rel)) continue;
    const srcLayer = rel.includes('/') ? rel.split('/')[0] : rel.slice(0, -3);
    const masked = fs.readFileSync(abs, 'utf8').replace(RUST_MASK_RE, s => s.replace(/[^\n]/g, ' '));
    const reported = new Set();
    for (const raw of extractCrateRefs(stripCfgTest(masked))) {
      const dst = ROOT_ALIASES[raw] || raw;
      if (reported.has(dst) || !isForbiddenServerEdge(srcLayer, dst)) continue;
      reported.add(dst);
      const key = `${rel} -> ${dst}`, msg = `[boundaries.server-dag] ${key} (forbidden ${srcLayer} -> ${dst} import)`;
      if (allowlist.has(key) && !strict) { tracked.push(msg); seenTracked.add(key); } else violations.push(msg);
    }
  }
  return { violations, tracked, removableAllowlist: [...allowlist].filter(k => !seenTracked.has(k)).sort() };
}

export function checkFrontendBoundary(root) {
  const appRel = fs.existsSync(path.join(root, 'apps', 'ui', 'src')) ? 'apps/ui' : 'product-design/app';
  const violations = [];
  const importRe = /(?:(?:import|export)\s+(?:[^'"\n;]*?\s+from\s+)?|import\s*\(|require\s*\(|@import\s+(?:url\()?)\s*['"]([^'"]+)['"]/g;
  for (const abs of walkFiles(path.join(root, appRel, 'src'), ['.ts', '.js', '.mjs', '.cjs', '.svelte', '.css'])) {
    const rel = path.relative(root, abs).replace(/\\/g, '/');
    const clean = fs.readFileSync(abs, 'utf8').replace(/\/\*[\s\S]*?\*\//g, '').replace(/(^|[^:])\/\/[^\n]*/g, '$1');
    for (const m of clean.matchAll(importRe)) {
      const spec = m[1];
      if (!spec) continue;
      if (/(?:^|\/)product-design\/web(?:\/|$)/.test(spec)) { violations.push(`[boundaries.frontend] ${rel}: forbidden import from legacy product-design/web ("${spec}")`); continue; }
      if (!spec.startsWith('.')) continue;
      const target = path.relative(root, path.resolve(path.dirname(abs), spec)).replace(/\\/g, '/');
      if (target === 'product-design/web' || target.startsWith('product-design/web/')) violations.push(`[boundaries.frontend] ${rel}: forbidden import from legacy product-design/web ("${spec}" -> ${target})`);
      else if (!target.startsWith(`${appRel}/`) && target !== 'product-design/tokens.json' && !target.startsWith('contracts/ts/')) violations.push(`[boundaries.frontend] ${rel}: import escapes ${appRel}/ ("${spec}" -> ${target})`);
    }
  }
  return { violations, tracked: [] };
}

export function runBoundaryChecks({ root, skipCargo = false, strict = false, metadata = null } = {}) {
  const r = root || process.cwd();
  const crates = skipCargo ? { violations: [], tracked: [] } : checkWorkspaceCrates(r, { strict, metadata });
  const server = checkServerLayerDag(r, { strict });
  const frontend = checkFrontendBoundary(r);
  const violations = [...crates.violations, ...server.violations, ...frontend.violations];
  const tracked = [...crates.tracked, ...server.tracked];
  return { ok: violations.length === 0, violations, tracked, summary: { violations: violations.length, trackedCrates: crates.tracked.length, trackedServerEdges: server.tracked.length, removableAllowlist: server.removableAllowlist.length, strict } };
}

function main() {
  const args = process.argv.slice(2), rootIdx = args.indexOf('--root');
  let root = rootIdx >= 0 && args[rootIdx + 1] ? path.resolve(args[rootIdx + 1]) : '';
  if (!root) { try { root = execFileSync('git', ['rev-parse', '--show-toplevel'], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim(); } catch { root = process.cwd(); } }
  const res = runBoundaryChecks({ root, skipCargo: args.includes('--skip-cargo'), strict: args.includes('--strict') });
  if (args.includes('--json')) console.log(JSON.stringify(res, null, 2));
  else if (!res.ok) console.error(`FAIL (${res.violations.length} architecture boundary violation(s)):\n  - ${res.violations.join('\n  - ')}`);
  else console.log(`PASS: architecture boundaries verified (0 new violations; ${res.summary.trackedCrates} tracked crate edge, ${res.summary.trackedServerEdges} ratchet-locked server edges).`);
  process.exit(res.ok ? 0 : 1);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
