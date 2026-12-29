import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import assert from 'node:assert/strict'

const ROOT = path.resolve(import.meta.dirname, '..')
const SKIP = /(^|\/)(third_party|node_modules|vendor)\//
const WORKERS_SUBDOMAINS = new Set(['your-subdomain', 'example'])
const HOME_FOLDERS = new Set(['you', 'me', 'example', 'owner', 'someone', 'test', 'x', 'o', '...', 'user', 'name'])
const ALLOWED_TEAM_IDS = new Set(['TEAM123456', 'ZMCG7MLDV9'])
// SHA-256 prefixes of allowlisted public addresses, private domains, and personal project/host/PII slugs
// (keeps this guard itself 100% personal-data-free).
const PUBLIC_ADDRESS_HASHES = new Set(['1c98fbbdb249369d'])
const PRIVATE_DOMAIN_HASHES = new Set(['0c2098625b2b3ab4'])
const PRIVATE_TOKEN_HASHES = new Set([
  '3e631893789d3b52',
  'b20ff723d6d4d849',
  '988cdd5d6e48e2b5',
  '8ad08c72dc394253',
  '9a4fdbeee21239de',
  'a21be84e949d9ce0',
  '2877503005e30219',
  'af262dce669f4fa2',
  'f11d49336cc97dd1',
  'aa03373ab39c744c',
  'fa12c8e4bf804c79',
  '9c5f1a41b18e2dbd',
  '3a5d2e70aa2dd52d',
  '0516cffb0ffedcd7',
  'e46656bc0453580c',
  '6b0dc2fb04e4471f',
  '9f2823c82a3e5b89',
])
const PERSONAL_MAIL_DOMAINS = /^(?:gmail|googlemail|icloud|me|mac|outlook|hotmail|yahoo|live|proton|protonmail)\.(?:com|me)$/i
const hashCache = new Map()
const tokHash = s => {
  const key = s.toLowerCase()
  let h = hashCache.get(key)
  if (!h) {
    h = createHash('sha256').update(key).digest('hex').slice(0, 16)
    hashCache.set(key, h)
  }
  return h
}

function isPrivateDomain(host) {
  const parts = String(host || '').toLowerCase().split('.').filter(Boolean)
  for (let i = 0; i <= parts.length - 2; i++) {
    if (PRIVATE_DOMAIN_HASHES.has(tokHash(parts.slice(i).join('.')))) return true
  }
  return false
}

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
    find: /[A-Za-z0-9._%+-]+@([a-z0-9.-]+\.[a-z]{2,})\b/gi,
    allowed: m => {
      if (PUBLIC_ADDRESS_HASHES.has(tokHash(m[0]))) return true
      const host = m[1].toLowerCase()
      return !PERSONAL_MAIL_DOMAINS.test(host) && !isPrivateDomain(host)
    },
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
    find: /DEVELOPMENT_TEAM\s*=\s*"?([A-Z0-9]{10})\b|<key>teamID<\/key>\s*<string>([A-Z0-9]{10})<|\bHIVE_APPLE_TEAM_ID:-([A-Z0-9]{10})\b|\(`([A-Z0-9]{10})`\)|"team_id"\s*:\s*"([A-Z0-9]{10})"/g,
    allowed: m => [m[1], m[2], m[3], m[4], m[5]].some(v => v && (/^X+$/.test(v) || ALLOWED_TEAM_IDS.has(v))),
  },
  {
    why: 'an Apple private-relay address is a real person; use sender<n>@privaterelay.appleid.com',
    find: /([A-Za-z0-9._%+-]+)@privaterelay\.appleid\.com/gi,
    allowed: m => /^sender\d+$/.test(m[1]),
  },
]

const TOKEN_RE = /[a-z][a-z0-9]*(?:'[a-z]+)?/gi
const TOKEN_WHY = 'a personal project, identity, or private host/domain leaked into core Hive; use generic placeholders (e.g. demo-app / example.edu)'

function scanHashedTokens(name, text, includeDomains) {
  const found = []
  let prev = null
  const addHit = idx => {
    const line = text.slice(0, idx).split('\n').length
    // Name the place, never the value, so a failing run doesn't print it either.
    found.push(`${name}:${line}  ${TOKEN_WHY}`)
  }
  for (const m of text.matchAll(TOKEN_RE)) {
    const cur = { low: m[0].toLowerCase(), start: m.index, end: m.index + m[0].length }
    if (PRIVATE_TOKEN_HASHES.has(tokHash(cur.low))) addHit(cur.start)
    if (prev) {
      const gap = text.slice(prev.end, cur.start)
      let sep = ''
      if (gap === '-' || gap === '_' || gap === '.') sep = gap
      else if (gap === '\\.') sep = '.'
      else if (/^\s+$/.test(gap)) sep = ' '
      if (sep) {
        const pair = prev.low + sep + cur.low
        const pairHash = tokHash(pair)
        if (PRIVATE_TOKEN_HASHES.has(pairHash) || (includeDomains && sep === '.' && PRIVATE_DOMAIN_HASHES.has(pairHash))) {
          addHit(prev.start)
        }
      }
    }
    prev = cur
  }
  return found
}

function scan(entries, { includeDomains = true } = {}) {
  const found = []
  for (const [name, text] of entries) {
    for (const rule of RULES) {
      for (const m of text.matchAll(rule.find)) {
        if (rule.allowed(m)) continue
        const line = text.slice(0, m.index).split('\n').length
        found.push(`${name}:${line}  ${rule.why}`)
      }
    }
    found.push(...scanHashedTokens(name, text, includeDomains))
  }
  return found
}

test("the repository holds none of the owner's personal details", t => {
  const files = trackedTextFiles()
  if (!files) return t.skip('not a git checkout')
  const found = scan(files.filter(([file]) => file !== path.relative(ROOT, import.meta.filename)), { includeDomains: true })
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

// Past github.com merges recorded a personal email/domain on public main;
// scan all commits after the newest ancestor baseline so new commits never leak details without blocking CI forever.
function commitRangeAfter(bases) {
  for (const base of bases) {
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
  const found = scan(log, { includeDomains: false })
  const recentLog = commits('%B', commitRangeAfter(['79cffb6f'])) || []
  for (const [name, msg] of recentLog) found.push(...scanHashedTokens(name, msg, true).filter(x => !found.includes(x)))
  assert.deepEqual(found, [], `Personal details in commit messages:\n${found.join('\n')}`)
})

test("no commit's author or committer is a personal mail address", t => {
  const log = commits('%ae %ce', commitRangeAfter(['1239c964', '43430d1d']))
  if (!log) return t.skip('not a git checkout')
  const found = scan(log, { includeDomains: false })
  assert.deepEqual(found, [], `Personal addresses as commit authors (set git's user.email to your GitHub no-reply address):\n${found.join('\n')}`)
})
