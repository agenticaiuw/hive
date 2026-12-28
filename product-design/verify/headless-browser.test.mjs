import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { extractUserDataDir, isChromiumProfileDir, isHiveOrphanedHeadlessProcess, isProcessAlive, launchHeadlessBrowser, parsePsEtime, runManagedCommand, sleep, sweepOrphanedHeadlessBrowsers } from './headless-browser.mjs';

function fakeBrowser(dir, { ready = true, ignoreTerm = false } = {}) {
  const script = path.join(dir, 'fake-chrome.sh'), helperPidFile = path.join(dir, 'helper.pid');
  fs.writeFileSync(script, ['#!/bin/sh', ignoreTerm ? 'trap "" TERM' : '', 'ud=""', 'for a in "$@"; do case "$a" in --user-data-dir=*) ud="${a#--user-data-dir=}" ;; esac; done', '[ -n "$ud" ] && mkdir -p "$ud/Default" && printf "{}" > "$ud/Local State"', `sleep 30 & echo $! > "${helperPidFile}"`, ready ? 'echo "DevTools listening on ws://127.0.0.1:19999/devtools/browser/fake" >&2' : '', 'wait'].filter(Boolean).join('\n') + '\n', { mode: 0o755 });
  return { script, helperPidFile };
}

test('orphan matcher targets only PPID=1 Hive headless Chrome/Brave and spares user browsers', () => {
  assert.deepEqual([parsePsEtime('45'), parsePsEtime('04:10'), parsePsEtime('2-01:00:00')], [45, 250, 176400]);
  assert.equal(extractUserDataDir('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/Users/you/Library/Application Support/Google/Chrome-headless --remote-debugging-port=0 about:blank'), '/Users/you/Library/Application Support/Google/Chrome-headless');
  const opts = { myPid: 9999, homeDir: '/Users/you', tmpDirs: ['/tmp', '/private/tmp'], minElapsedSecs: 60 }, mk = (ppid, elapsedSecs, args) => ({ pid: 5001, ppid, pgid: 5001, elapsedSecs, args });
  for (const ok of ['/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/hive-focus-e2e-1 about:blank', '/Applications/Brave Browser.app/Contents/MacOS/Brave Browser --headless=new --user-data-dir=/private/tmp/hive-v5-test-2 about:blank', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless --user-data-dir=/Users/you/Library/Application Support/Google/Chrome-headless --disable-gpu', '/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer) --type=renderer --user-data-dir=/tmp/hive-audit-abc']) assert.equal(isHiveOrphanedHeadlessProcess(mk(1, 600, ok), opts), true, ok);
  for (const [ppid, el, bad] of [[1, 3600, '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'], [1, 3600, '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --user-data-dir=/Users/you/Library/Application Support/Google/Chrome'], [1, 3600, '/Applications/Brave Browser.app/Contents/MacOS/Brave Browser --user-data-dir=/Users/you/Library/Application Support/BraveSoftware/Brave-Browser'], [1, 3600, '/Applications/Safari.app/Contents/MacOS/Safari --headless --user-data-dir=/tmp/hive-fake'], [4242, 600, '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/hive-ui-verify-4242 about:blank'], [1, 10, '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/hive-ui-verify-1 about:blank'], [1, 3600, '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/playwright-profile-1 about:blank'], [1, 3600, '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --headless=new --user-data-dir=/tmp/hive-x/../real']]) assert.equal(isHiveOrphanedHeadlessProcess(mk(ppid, el, bad), opts), false, bad);
});

test('launchHeadlessBrowser and runManagedCommand tear down process groups and clean profiles', { skip: process.platform === 'win32' }, async () => {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'hive-hb-unit-'));
  try {
    const { script, helperPidFile } = fakeBrowser(work, { ready: true, ignoreTerm: true });
    const b = await launchHeadlessBrowser({ chromePath: script, prefix: 'hive-hb-test', tmpDir: work, graceMs: 150, sweepOrphans: false });
    for (let i = 0; i < 40 && !fs.existsSync(helperPidFile); i++) await sleep(25);
    const hPid = Number(fs.readFileSync(helperPidFile, 'utf8').trim());
    assert.ok(isProcessAlive(b.pid) && isProcessAlive(hPid) && fs.existsSync(b.userDataDir));
    await b.close({ grace: 150 });
    assert.ok(!isProcessAlive(b.pid) && !isProcessAlive(hPid) && !fs.existsSync(b.userDataDir));
    const wTo = path.join(work, 'to'); fs.mkdirSync(wTo, { recursive: true });
    const { script: hangS, helperPidFile: hangH } = fakeBrowser(wTo, { ready: false });
    await assert.rejects(() => launchHeadlessBrowser({ chromePath: hangS, prefix: 'hive-hb-to', tmpDir: wTo, startupTimeoutMs: 300, graceMs: 150, sweepOrphans: false }), /startup timeout/);
    assert.ok(!isProcessAlive(Number(fs.readFileSync(hangH, 'utf8').trim())) && fs.readdirSync(wTo).filter(n => n.startsWith('hive-hb-to-')).length === 0);
    const wSig = path.join(work, 'sig'); fs.mkdirSync(wSig, { recursive: true });
    const { script: sigS, helperPidFile: sigH } = fakeBrowser(wSig, { ready: true }), infoF = path.join(wSig, 'info.json'), modUrl = new URL('./headless-browser.mjs', import.meta.url).href;
    const runner = spawn(process.execPath, ['--input-type=module', '-e', `import fs from 'node:fs'; import { launchHeadlessBrowser } from ${JSON.stringify(modUrl)}; const b = await launchHeadlessBrowser({ chromePath: ${JSON.stringify(sigS)}, prefix: 'hive-hb-sig', tmpDir: ${JSON.stringify(wSig)}, graceMs: 200, sweepOrphans: false }); fs.writeFileSync(${JSON.stringify(infoF)}, JSON.stringify({ pid: b.pid, dir: b.userDataDir })); setInterval(() => {}, 1000);`], { stdio: 'ignore' });
    for (let i = 0; i < 80 && (!fs.existsSync(infoF) || !fs.existsSync(sigH)); i++) await sleep(25);
    const info = JSON.parse(fs.readFileSync(infoF, 'utf8')), shPid = Number(fs.readFileSync(sigH, 'utf8').trim());
    runner.kill('SIGTERM'); await new Promise(r => runner.once('exit', r));
    for (let i = 0; i < 40 && (isProcessAlive(info.pid) || isProcessAlive(shPid)); i++) await sleep(25);
    assert.ok(!isProcessAlive(info.pid) && !isProcessAlive(shPid) && !fs.existsSync(info.dir));
    const gcPidF = path.join(work, 'gc.pid');
    const res = await runManagedCommand('sh', ['-c', `sh -c 'trap "" TERM; sleep 30' & echo $! > "${gcPidF}"; wait`], { timeoutMs: 350, graceMs: 200 });
    assert.ok(res.timedOut && !isProcessAlive(Number(fs.readFileSync(gcPidF, 'utf8').trim())));
    const stale = path.join(work, 'hive-stale-e2e-1'), keep = path.join(work, 'hive-generated-mac-apps');
    fs.mkdirSync(path.join(stale, 'Default'), { recursive: true }); fs.writeFileSync(path.join(stale, 'Local State'), '{}');
    fs.mkdirSync(keep, { recursive: true }); fs.writeFileSync(path.join(keep, 'a.txt'), 'keep');
    assert.ok(isChromiumProfileDir(stale) && !isChromiumProfileDir(keep));
    const rep = sweepOrphanedHeadlessBrowsers({ tmpDirs: [work], homeDir: '', minProfileAgeMs: 0, minElapsedSecs: 60 });
    assert.ok(rep.removedDirs.includes(stale) && !fs.existsSync(stale) && fs.existsSync(keep));
  } finally { fs.rmSync(work, { recursive: true, force: true }); }
});
