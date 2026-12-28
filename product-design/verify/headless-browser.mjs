// Shared headless Chromium/Brave launcher, process-group runner, and safe PPID=1 orphan reaper.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync, spawn } from 'node:child_process';

const SENTINELS = ['Local State', 'DevToolsActivePort', 'SingletonLock', 'SingletonCookie', 'SingletonSocket', 'First Run', path.join('Default', 'Preferences'), path.join('Default', 'Cache')];
const HL_SEGS = new Set(['chrome-headless', 'chromium-headless', 'brave-browser-headless']);
const norm = p => String(p || '').trim().replace(/\\/g, '/').replace(/\/+$/, '').replace(/^\/private\/tmp(?=\/|$)/, '/tmp');

export function findChrome(env = process.env) {
  for (const p of [env.CHROME_PATH, '/opt/chromium/chrome', '/usr/bin/google-chrome', '/usr/bin/google-chrome-stable', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/Applications/Brave Browser.app/Contents/MacOS/Brave Browser', '/usr/bin/chromium', '/usr/bin/chromium-browser', '/Applications/Chromium.app/Contents/MacOS/Chromium']) if (p && fs.existsSync(p)) return p;
  const pw = path.join(env.HOME || '/root', '.cache', 'ms-playwright');
  if (fs.existsSync(pw)) for (const d of fs.readdirSync(pw).filter(x => x.startsWith('chromium')).sort().reverse()) for (const s of ['chrome-linux/chrome', 'chrome-linux64/chrome', 'chrome-mac/Chromium.app/Contents/MacOS/Chromium', 'chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing']) { const p = path.join(pw, d, s); if (fs.existsSync(p)) return p; }
  return '';
}
export const sleep = ms => new Promise(r => setTimeout(r, ms));
export const isProcessAlive = pid => { if (!Number.isInteger(pid) || pid <= 1) return false; try { process.kill(pid, 0); return true; } catch (e) { return e?.code === 'EPERM'; } };
export const isProcessGroupAlive = pg => !Number.isInteger(pg) || pg <= 1 ? false : process.platform === 'win32' ? isProcessAlive(pg) : (() => { try { process.kill(-pg, 0); return true; } catch (e) { return e?.code === 'EPERM' || isProcessAlive(pg); } })();
export function killProcessGroup(pid, signal = 'SIGTERM') {
  if (!Number.isInteger(pid) || pid <= 1) return;
  if (process.platform === 'win32') { try { execFileSync('taskkill', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore' }); } catch {} try { process.kill(pid, signal); } catch {} return; }
  try { process.kill(-pid, signal); } catch {} try { process.kill(pid, signal); } catch {}
}
export async function terminateProcessGroup(pid, { graceMs = 1500, pollMs = 40 } = {}) {
  if (!isProcessGroupAlive(pid)) return;
  killProcessGroup(pid, 'SIGTERM');
  for (const end = Date.now() + Math.max(0, graceMs); Date.now() < end && isProcessGroupAlive(pid); ) await sleep(pollMs);
  if (isProcessGroupAlive(pid)) { killProcessGroup(pid, 'SIGKILL'); for (const end = Date.now() + 400; Date.now() < end && isProcessGroupAlive(pid); ) await sleep(25); }
}
export const removeDirBestEffort = d => { if (!d) return false; try { fs.rmSync(d, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 }); return !fs.existsSync(d); } catch { return false; } };
function bindSignals(onExit, onSig) {
  const fns = [['SIGINT', 130], ['SIGTERM', 143], ['SIGHUP', 129]].map(([s, c]) => { const fn = async () => { await onSig(); process.exit(c); }; process.on(s, fn); return [s, fn]; });
  process.on('exit', onExit); return () => { process.removeListener('exit', onExit); for (const [s, fn] of fns) process.removeListener(s, fn); };
}
export function parsePsEtime(raw) {
  const s = String(raw || '').trim(); if (!s) return null;
  const i = s.indexOf('-'), d = i >= 0 ? Number(s.slice(0, i)) : 0, p = (i >= 0 ? s.slice(i + 1) : s).split(':').map(Number);
  return !Number.isInteger(d) || d < 0 || !p.length || p.length > 3 || p.some(n => !Number.isInteger(n) || n < 0) ? null : d * 86400 + (p.length === 1 ? p[0] : p.length === 2 ? p[0] * 60 + p[1] : p[0] * 3600 + p[1] * 60 + p[2]);
}
export function extractUserDataDir(args) {
  const s = String(args || ''), m = s.match(/(?:^|\s)--user-data-dir(?:=|\s+)/); if (!m) return '';
  const r = s.slice(m.index + m[0].length); if (!r) return '';
  if (r[0] === '"' || r[0] === "'") { const e = r.indexOf(r[0], 1); return (e > 0 ? r.slice(1, e) : r.slice(1)).trim(); }
  const stop = r.search(/\s+(?:--?[A-Za-z]|about:|https?:|file:|data:)/); return (stop >= 0 ? r.slice(0, stop) : r).trim();
}
export const defaultTempRoots = () => { const r = ['/tmp', '/private/tmp', os.tmpdir()]; try { r.push(fs.realpathSync(os.tmpdir())); } catch {} return [...new Set(r.map(x => String(x || '').replace(/\/+$/, '')).filter(Boolean))]; };
export function isHiveOrphanedHeadlessProcess(proc, { myPid = process.pid, homeDir = os.homedir(), tmpDirs = defaultTempRoots(), minElapsedSecs = 60 } = {}) {
  if (!proc || proc.ppid !== 1 || proc.pid <= 1 || proc.pid === myPid || (minElapsedSecs > 0 && proc.elapsedSecs < minElapsedSecs)) return false;
  const low = String(proc.args || '').toLowerCase();
  if (/\bsafari\.app\b|\/safari\b|\bfirefox\b/.test(low) || !/(google chrome|brave browser|chromium|chrome-headless-shell|headless_shell)|(?:^|\/)(?:google-chrome(?:-stable|-beta|-unstable)?|chrome)(?:\s|$)/.test(low)) return false;
  const dir = extractUserDataDir(proc.args); if (!dir || dir.includes('..') || dir.includes('\0')) return false;
  const nd = norm(dir), inTmp = tmpDirs.some(r => { const nr = norm(r); return nr && nd.startsWith(`${nr}/`) && /^hive-.+/.test(nd.slice(nr.length + 1).split('/')[0] || ''); });
  const parts = nd.split('/').filter(Boolean).map(x => x.toLowerCase()), nh = norm(homeDir).toLowerCase();
  const inApp = parts.some(seg => HL_SEGS.has(seg)) && (!nh || nd.toLowerCase().startsWith(`${nh}/`) || parts.includes('application support'));
  return (inTmp || inApp) && (/(?:^|\s)--headless(?:=(?:new|old))?(?:\s|$)|chrome-headless-shell|headless_shell/i.test(proc.args) || (inTmp && /(?:^|\s)--type=[a-z0-9_-]+(?:\s|$)/i.test(proc.args)));
}
export const isChromiumProfileDir = d => { try { const st = fs.lstatSync(d); if (!st.isDirectory() || st.isSymbolicLink()) return false; } catch { return false; } return SENTINELS.some(rel => { try { return fs.existsSync(path.join(d, rel)); } catch { return false; } }); };
const listProcs = () => process.platform === 'win32' ? [] : (() => { try { return execFileSync('ps', ['-axo', 'pid=,ppid=,pgid=,etime=,args='], { encoding: 'utf8', maxBuffer: 16 << 20, stdio: ['ignore', 'pipe', 'ignore'] }).split('\n').map(l => l.trim().match(/^(\d+)\s+(\d+)\s+(\d+)\s+([0-9:-]+)\s+([\s\S]+)$/)).filter(Boolean).map(m => ({ pid: +m[1], ppid: +m[2], pgid: +m[3], elapsedSecs: parsePsEtime(m[4]), args: m[5].trim() })).filter(p => p.elapsedSecs !== null); } catch { return []; } })();

export function sweepOrphanedHeadlessBrowsers({ dryRun = false, minElapsedSecs = 60, minProfileAgeMs = 300_000, homeDir = os.homedir(), tmpDirs = defaultTempRoots(), cleanProfileDirs = true } = {}) {
  if (process.platform === 'win32') return { matchedPids: [], killedPids: [], removedDirs: [] };
  const procs = listProcs(), matched = procs.filter(p => isHiveOrphanedHeadlessProcess(p, { myPid: process.pid, homeDir, tmpDirs, minElapsedSecs })), kids = new Map();
  for (const p of procs) (kids.get(p.ppid) || kids.set(p.ppid, []).get(p.ppid)).push(p.pid);
  const seenP = new Set(matched.map(p => p.pid)), q = [...seenP]; while (q.length) for (const c of kids.get(q.shift()) || []) if (!seenP.has(c)) { seenP.add(c); q.push(c); }
  const targets = [...seenP], reaped = new Set(matched.map(p => norm(extractUserDataDir(p.args))).filter(Boolean)), killedPids = [];
  if (!dryRun && targets.length) {
    const ownPg = procs.find(p => p.pid === process.pid)?.pgid || -1, pgs = new Set(matched.filter(p => p.pgid === p.pid && p.pgid > 1 && p.pgid !== ownPg).map(p => p.pgid));
    for (const pg of pgs) killProcessGroup(pg, 'SIGTERM'); for (const pid of targets) if (pid !== process.pid) { try { process.kill(pid, 'SIGTERM'); killedPids.push(pid); } catch {} }
    for (const end = Date.now() + 400; Date.now() < end && targets.some(isProcessAlive); ) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 25);
    for (const pg of pgs) if (isProcessGroupAlive(pg)) killProcessGroup(pg, 'SIGKILL'); for (const pid of targets) if (pid !== process.pid && isProcessAlive(pid)) { try { process.kill(pid, 'SIGKILL'); } catch {} }
  }
  const removedDirs = [];
  if (cleanProfileDirs) {
    const active = new Set((dryRun ? procs : listProcs()).map(p => norm(extractUserDataDir(p.args))).filter(Boolean)), now = Date.now(), cands = new Set(), seen = new Set();
    for (const r of tmpDirs) { try { for (const n of fs.readdirSync(r)) if (n.startsWith('hive-') && n.length > 5) cands.add(path.join(r, n)); } catch {} }
    if (homeDir) for (const rel of ['Library/Application Support/Google/Chrome-headless', 'Library/Application Support/Chromium-headless', 'Library/Application Support/BraveSoftware/Brave-Browser-headless']) { const p = path.join(homeDir, rel); if (fs.existsSync(p)) cands.add(p); }
    for (const d of cands) { const nd = norm(d); if (seen.has(nd) || active.has(nd) || !isChromiumProfileDir(d)) continue; seen.add(nd); let mt = 0; try { mt = fs.lstatSync(d).mtimeMs; } catch { continue; } if ((reaped.has(nd) || minProfileAgeMs <= 0 || now - mt >= minProfileAgeMs) && (dryRun || removeDirBestEffort(d))) removedDirs.push(d); }
  }
  return { matchedPids: targets, killedPids, removedDirs };
}
export async function launchHeadlessBrowser({ chromePath = findChrome(), prefix = 'hive-ui-verify', tmpDir = '/tmp', extraArgs = [], startupTimeoutMs = 30_000, graceMs = 1500, sweepOrphans = true, sweepMinElapsedSecs = 60 } = {}) {
  if (!chromePath || !fs.existsSync(chromePath)) throw new Error(`headless Chromium not found (${chromePath || 'none'})`);
  if (sweepOrphans) { try { sweepOrphanedHeadlessBrowsers({ minElapsedSecs: sweepMinElapsedSecs }); } catch {} }
  const userDataDir = fs.mkdtempSync(path.join(fs.existsSync(tmpDir) ? tmpDir : os.tmpdir(), `${prefix}-${process.pid}-`));
  const child = spawn(chromePath, ['--headless=new', '--no-sandbox', '--disable-gpu', '--disable-dev-shm-usage', '--no-first-run', '--no-default-browser-check', '--disable-background-networking', '--disable-component-update', '--disable-extensions', '--disable-sync', '--mute-audio', '--disable-crash-reporter', '--disable-breakpad', '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1', `--user-data-dir=${userDataDir}`, ...extraArgs, 'about:blank'], { stdio: ['ignore', 'pipe', 'pipe'], detached: process.platform !== 'win32' });
  const pid = child.pid; let closed = false, closePromise = null;
  const close = async ({ ws, grace = graceMs } = {}) => closePromise ??= (async () => {
    if (ws) { try { if (ws.readyState === 1) { ws.send(JSON.stringify({ id: 999999, method: 'Browser.close', params: {} })); await sleep(80); } } catch {} try { ws.close(); } catch {} }
    if (!closed) { closed = true; if (pid) await terminateProcessGroup(pid, { graceMs: grace }); removeDirBestEffort(userDataDir); } detach();
  })();
  const detach = bindSignals(() => { if (!closed) { closed = true; if (pid) killProcessGroup(pid, 'SIGKILL'); removeDirBestEffort(userDataDir); } }, () => close({ grace: Math.min(graceMs, 800) }));
  let wsUrl;
  try {
    wsUrl = await new Promise((resolve, reject) => {
      let buf = '', done = false; const fin = (e, v) => { if (done) return; done = true; clearTimeout(to); clearInterval(poll); e ? reject(e) : resolve(v); };
      const to = setTimeout(() => fin(new Error(`Chromium startup timeout (${chromePath}): ${buf.trim().slice(-400)}`)), startupTimeoutMs);
      const poll = setInterval(() => { try { const l = fs.readFileSync(path.join(userDataDir, 'DevToolsActivePort'), 'utf8').trim().split(/\r?\n/); if (l[0] && l[1]) fin(null, `ws://127.0.0.1:${l[0].trim()}${l[1].trim()}`); } catch {} }, 150);
      child.stderr.on('data', d => { buf += d; const m = buf.match(/DevTools listening on (ws:\/\/[^\s]+)/); if (m) fin(null, m[1]); });
      child.on('error', e => fin(new Error(`Chromium spawn error (${chromePath}): ${e.message}`)));
      child.on('exit', (c, s) => fin(new Error(`Chromium exited (${c ?? s}) before DevTools ready (${chromePath}): ${buf.trim().slice(-400)}`)));
    });
  } catch (err) { await close({ grace: 500 }); throw err; }
  return { child, pid, userDataDir, wsUrl, close };
}
export async function runManagedCommand(command, args = [], { cwd = process.cwd(), env = process.env, shell = false, timeoutMs = 90_000, graceMs = 2500 } = {}) {
  const child = spawn(command, args, { cwd, env, shell, stdio: ['ignore', 'pipe', 'pipe'], detached: process.platform !== 'win32' });
  const pid = child.pid; let stdout = '', stderr = '', timedOut = false, settled = false;
  child.stdout?.on('data', d => { stdout += d.toString('utf8'); }); child.stderr?.on('data', d => { stderr += d.toString('utf8'); });
  const detach = bindSignals(() => { if (!settled && pid) killProcessGroup(pid, 'SIGKILL'); }, async () => { if (!settled && pid) await terminateProcessGroup(pid, { graceMs: Math.min(graceMs, 1500) }); detach(); });
  return await new Promise(resolve => {
    let timer = null; const fin = (status, signal) => { if (settled) return; settled = true; if (timer) clearTimeout(timer); detach(); resolve({ status, signal, stdout, stderr, timedOut }); };
    if (timeoutMs > 0) timer = setTimeout(async () => { if (settled) return; timedOut = true; if (pid) await terminateProcessGroup(pid, { graceMs }); fin(124, 'SIGTERM'); }, timeoutMs);
    child.on('error', e => { if (!timedOut) { stderr += `\n${e.message}`; fin(1, null); } }); child.on('close', (c, s) => { if (!timedOut) fin(c ?? (s ? 1 : 0), s); });
  });
}
