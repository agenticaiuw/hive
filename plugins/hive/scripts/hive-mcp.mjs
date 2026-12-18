#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

const home = homedir();
const candidates = [
  process.env.HIVE_BIN,
  ...(process.platform === 'darwin'
    ? ['/Applications/Hive.app/Contents/MacOS/hive', join(home, 'Applications/Hive.app/Contents/MacOS/hive')]
    : process.platform === 'win32'
      ? [join(process.env.LOCALAPPDATA || join(home, 'AppData/Local'), 'Hive/hive.exe')]
      : []),
  join(home, '.local/bin/hive'),
  '/opt/homebrew/bin/hive',
  '/usr/local/bin/hive',
].filter(Boolean);

const bin = candidates.find((p) => existsSync(p)) || (process.platform === 'win32' ? 'hive.exe' : 'hive');
const child = spawn(bin, ['mcp'], { stdio: 'inherit' });
child.on('error', (err) => {
  process.stderr.write(
    `Hive binary not found (${err.message}). Install Hive from https://github.com/agenticaiuw/hive/releases/latest and reopen Hive once.\n`,
  );
  process.exit(1);
});
child.on('exit', (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  process.exit(code ?? 0);
});
