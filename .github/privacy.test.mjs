import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import assert from 'node:assert/strict'

const ROOT = path.resolve(import.meta.dirname, '..')
const SKIP = /(^|\/)(third_party|node_modules|vendor)\//
const WORKERS_SUBDOMAINS = new Set(['your-subdomain', 'example'])
const PUBLIC_ADDRESSES = new Set(['registrar@wisc.edu'])
const HOME_FOLDERS = new Set(['you', 'me', 'example', 'owner', 'someone', 'test', 'x', 'o', '...', 'user', 'name'])
// SHA-256 prefixes of personal project/host slugs (keeps this guard itself 100% personal-data-free).
const PRIVATE_TOKEN_HASHES = new Set(['3e631893789d3b52', 'b20ff723d6d4d849', '988cdd5d6e48e2b5', '8ad08c72dc394253', '9a4fdbeee21239de', 'a21be84e949d9ce0', '2877503005e30219', 'af262dce669f4fa2'])
const tokHash = s => createHash('sha256').update(s.toLowerCase()).digest('hex').slice(0, 16)

function trackedTextFiles() {
  let listed
  try {
    listed = execFileSync('git', ['-C', ROOT, 'ls-files', '-z'], { encoding: 'utf8', maxBuffer: 64 << 20 })
  } catch {
    return null
  }
  const files = []
  for (const file of listed.split('\0')) {
    if (!file || SKIP.test(file)) continue
    let text
    try {
      const data = fs.readFileSync(path.join(ROOT, file))
      if (data.subarray(0, 8192).includes(0)) continue
      text = data.toString('utf8')
    } catch {
      continue
    }
    files.push([file, text])
  }
  return files
}

const RULES = [
  {
    why: 'a workers.dev address names a real Cloudflare account; use <worker>.your-subdomain.workers.dev',
    find: /\b[a-z0-9-]+\.([a-z0-9-]+)\.workers\.dev\b/gi,
    allowed: m => WORKERS_SUBDOMAINS.has(m[1].toLowerCase()),
  },
  {
    why: 'a personal mail address; use an example.com / example.edu address',
    find: /[A-Za-z0-9._%+-]+@(?:gmail|googlemail|icloud|me|mac|outlook|hotmail|yahoo|live|proton|protonmail)\.(?:com|me)\b|[A-Za-z0-9._%+-]+@(?:[a-z0-9-]+\.)*wisc\.edu\b/gi,
    allowed: m => PUBLIC_ADDRESSES.has(m[0].toLowerCase()),
  },
  {
    why: 'a real home folder; use /Users/you',
    find: /\/Users\/([A-Za-z0-9._-]+)/g,
    allowed: m => HOME_FOLDERS.has(m[1].toLowerCase()) || m[1] === '...',
  },
  {
    why: 'an Xcode file header names its author',
    find: /^\/\/ +Created by [^\n]+ on \d/gm,
    allowed: () => false,
  },
  {
    why: "an Apple team ID names the owner's developer account; scripts read it from the Mac's signing certificate",
    find: /DEVELOPMENT_TEAM\s*=\s*"?([A-Z0-9]{10})\b|<key>teamID<\/key>\s*<string>([A-Z0-9]{10})<|\bHIVE_APPLE_TEAM_ID:-([A-Z0-9]{10})\b|\(`([A-Z0-9]{10})`\)/g,
    allowed: m => [m[1], m[2], m[3], m[4]].some(v => v && /^X+$/.test(v)),
  },
  {
    why: 'an Apple private-relay address is a real person; use sender<n>@privaterelay.appleid.com',
    find: /([A-Za-z0-9._%+-]+)@privaterelay\.appleid\.com/gi,
    allowed: m => /^sender\d+$/.test(m[1]),
  },
  {
    why: 'a personal project or private host name leaked into core Hive; use generic placeholders (e.g. demo-app)',
    find: /\b[a-z][a-z0-9]{2,}(?:[-_ ][a-z][a-z0-9]{2,})?\b/gi,
    allowed: m => !PRIVATE_TOKEN_HASHES.has(tokHash(m[0])),
  },
]

function scan(entries) {
  const found = []
  for (const [name, text] of entries) {
    for (const rule of RULES) {
      for (const m of text.matchAll(rule.find)) {
        if (rule.allowed(m)) continue
        const line = text.slice(0, m.index).split('\n').length
        // Name the place, never the value, so a failing run doesn't print it either.
        found.push(`${name}:${line}  ${rule.why}`)
      }
    }
  }
  return found
}

test("the repository holds none of the owner's personal details", t => {
  const files = trackedTextFiles()
  if (!files) return t.skip('not a git checkout')
  const found = scan(files.filter(([file]) => file !== path.relative(ROOT, import.meta.filename)))
  assert.deepEqual(found, [], `Personal details in the repository:\n${found.join('\n')}`)
})

// Each commit as [`commit <hash>`, the part of it the format picks], or null outside a git checkout.
function commits(format, range = 'HEAD') {
  let log
  try {
    log = execFileSync('git', ['-C', ROOT, 'log', range, `--format=%h%x00${format}%x01`], { encoding: 'utf8', maxBuffer: 256 << 20 })
  } catch {
    return null
  }
  return log.split('\x01').filter(c => c.includes('\0')).map(c => c.trim().split('\0')).map(([h, m]) => [`commit ${h}`, m])
}

// Past github.com merges (up to 43430d1d and PR #30 / 1239c964) recorded a personal email on public main;
// scan all commits after the newest ancestor baseline so new commits never leak emails without blocking CI forever.
function authorEmailRange() {
  for (const base of ['1239c964', '43430d1d']) {
    try {
      execFileSync('git', ['-C', ROOT, 'merge-base', '--is-ancestor', base, 'HEAD'], { stdio: 'ignore' })
      return `${base}..HEAD`
    } catch {}
  }
  return 'HEAD'
}

test("no commit message holds the owner's personal details", t => {
  const log = commits('%B')
  if (!log) return t.skip('not a git checkout')
  const found = scan(log)
  assert.deepEqual(found, [], `Personal details in commit messages:\n${found.join('\n')}`)
})

test("no commit's author or committer is a personal mail address", t => {
  const log = commits('%ae %ce', authorEmailRange())
  if (!log) return t.skip('not a git checkout')
  const found = scan(log)
  assert.deepEqual(found, [], `Personal addresses as commit authors (set git's user.email to your GitHub no-reply address):\n${found.join('\n')}`)
})
