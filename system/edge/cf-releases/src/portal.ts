/**
 * HTML rendering helpers for the public Releases & CI status portal.
 */

export function escHtml(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

export function renderPortalHtml(
  origin: string,
  version: string,
  artifacts: Array<{ key: string; size: number }>,
  ciData: { jobs?: Array<Record<string, unknown>>; builders?: Array<Record<string, unknown>> }
): string {
  const latestFiles = artifacts.filter((a) => a.key.startsWith('latest/'));
  const rows = latestFiles
    .map((a) => {
      const name = a.key.slice('latest/'.length);
      const mb =
        a.size >= 1048576 ? `${(a.size / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(a.size / 1024))} KB`;
      return `<tr><td><a href="/latest/${escHtml(name)}">${escHtml(name)}</a></td><td>${mb}</td></tr>`;
    })
    .join('');
  const jobs = (ciData.jobs || [])
    .slice(0, 12)
    .map((j) => {
      const st = String(j.conclusion || j.status || '');
      const color = st === 'success' ? '#34d399' : st === 'failure' ? '#f87171' : '#fbbf24';
      return `<tr><td><a href="/ci/runs/${escHtml(String(j.id))}">#${escHtml(String(j.id))}</a></td><td>${escHtml(String(j.platform))} (${escHtml(String(j.run_mode))})</td><td><code>${escHtml(String(j.sha).slice(0, 12))}</code></td><td style="color:${color}">${escHtml(st)}</td><td>${escHtml(String(j.summary || j.phase || ''))}</td></tr>`;
    })
    .join('');
  return `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Hive Releases &amp; CI</title>
<style>body{margin:0;background:#0b0d12;color:#e5e7eb;font:14px/1.5 -apple-system,BlinkMacSystemFont,sans-serif;padding:28px}.wrap{max-width:920px;margin:0 auto}h1,h2{margin:0 0 12px}.meta{display:flex;flex-wrap:wrap;gap:12px;align-items:center}code{background:#161b26;padding:2px 6px;border-radius:6px}table{width:100%;border-collapse:collapse;margin-bottom:24px;background:#121620;border-radius:10px;overflow:hidden}th,td{padding:10px 12px;border-bottom:1px solid #1f2533;text-align:left}a{color:#60a5fa;text-decoration:none}</style>
<div class="wrap"><h1>Hive Releases &amp; CI</h1><p class="meta"><span>Latest: <code>${escHtml(version || 'uninitialized')}</code></span><a href="${escHtml(origin)}/manifest.plist">iOS OTA manifest.plist</a><a href="${escHtml(origin)}/source.json">SideStore source.json</a><a href="${escHtml(origin)}/api/ci/runs">JSON CI status</a></p>
<h2>Latest Artifacts</h2><table><thead><tr><th>Artifact</th><th>Size</th></tr></thead><tbody>${rows || '<tr><td colspan="2">No artifacts uploaded yet</td></tr>'}</tbody></table>
<h2>Recent CI Runs</h2><table><thead><tr><th>Run</th><th>Builder</th><th>Commit</th><th>Status</th><th>Summary</th></tr></thead><tbody>${jobs || '<tr><td colspan="5">No CI runs yet</td></tr>'}</tbody></table></div>`;
}

export function renderRunHtml(j: Record<string, unknown>): string {
  return `<!doctype html><meta charset="utf-8"><title>Hive CI Run #${escHtml(String(j.id))}</title>
<style>body{margin:0;background:#0b0d12;color:#e5e7eb;font:14px/1.5 -apple-system,sans-serif;padding:28px}.wrap{max-width:900px;margin:0 auto}.meta{display:flex;flex-wrap:wrap;gap:12px;align-items:center}pre{background:#121620;padding:16px;border-radius:10px;overflow:auto;white-space:pre-wrap}a{color:#60a5fa}</style>
<div class="wrap"><p><a href="/">← Hive Releases &amp; CI</a></p><h1>CI Run #${escHtml(String(j.id))} (${escHtml(String(j.platform))}, ${escHtml(String(j.run_mode))})</h1>
<p class="meta"><span>Commit: <code>${escHtml(String(j.sha))}</code></span><span>Status: <b>${escHtml(String(j.conclusion || j.status))}</b></span></p>
<p>${escHtml(String(j.summary || j.phase || ''))}</p>
<pre>${escHtml(String(j.log_tail || '(no log output yet)'))}</pre></div>`;
}
