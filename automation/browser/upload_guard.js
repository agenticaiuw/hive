// Upload, localhost-bridge, focus-isolation, and password-entry security guards for browser tools.

export const isLocalhostUrl = (raw) =>
  /^https?:\/\/(?:localhost|127\.0\.0\.1|\[::1\]|[a-z0-9-]+(?:\.[a-z0-9-]+)*\.localhost)(?::\d+)?(?:[/?#]|$)/i.test(String(raw || '').trim());

export const checkBrowserJsUploadGuard = (tabUrl, code) => {
  if (isLocalhostUrl(tabUrl)) return null;
  const src = String(code || '');
  if (/\bhttps?:\/\/(?:localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?![a-z0-9.-])/i.test(src)) {
    return 'Refused to run browser_js on a non-localhost tab referencing localhost/127.0.0.1/[::1]: cross-origin localhost bridge access is blocked.';
  }
  if (/\bfile:\/\//i.test(src)) {
    return 'Refused to run browser_js on a non-localhost tab referencing file://: local filesystem access is blocked.';
  }
  if (/\bshowOpenFilePicker\b/.test(src)) {
    return 'Refused to run browser_js referencing showOpenFilePicker: OS file pickers are blocked on non-localhost tabs.';
  }
  if (
    /(?:input\s*\[\s*type\s*=\s*["']?file["']?\s*\]|\.type\s*=\s*["']file["']|setAttribute\s*\(\s*["']type["']\s*,\s*["']file["']\s*\))/i.test(src)
    && /(?:\.click\s*\(|\[\s*["']click["']\s*\]\s*\(|new\s+MouseEvent\s*\(\s*["']click["'])/i.test(src)
  ) {
    return 'Refused to run browser_js invoking .click() on input[type=file]: OS file pickers are blocked on non-localhost tabs.';
  }
  return null;
};

export async function runJs(tab, code) {
  // Never let agent scripts (including inside same-origin iframes) steal OS focus or pop native dialogs in background tabs.
  const runGuarded = async (c) => {
    const saved = [];
    if (!document.hasFocus()) {
      const wins = [window, ...Array.from(document.querySelectorAll('iframe'), (f) => { try { return f.contentWindow; } catch { return null; } }).filter(Boolean)];
      for (const w of wins) try {
        const ef = w.HTMLElement.prototype.focus;
        saved.push([w, w.focus, ef, w.alert, w.confirm, w.prompt]);
        w.focus = () => {}; w.alert = () => {}; w.confirm = () => false; w.prompt = () => null;
        w.HTMLElement.prototype.focus = function (o) { return ef.call(this, Object.assign({ preventScroll: true }, o || {})); };
      } catch {}
    }
    try { return { value: await (0, eval)(c) }; }
    catch (e) { return { error: String(e?.message || e) }; }
    finally { for (const [w, wf, ef, a, cf, p] of saved) try { w.focus = wf; w.HTMLElement.prototype.focus = ef; w.alert = a; w.confirm = cf; w.prompt = p; } catch {} }
  };
  try { await chrome.userScripts.getScripts(); } catch {
    const isSafari = /Safari/i.test(navigator.userAgent || '') && !/Chrome|Chromium|Edg/i.test(navigator.userAgent || '');
    const hint = isSafari ? 'Allow Hive in Safari Settings → Extensions' : 'Turn on "Allow user scripts" for Hive in chrome://extensions';
    const [r] = await chrome.scripting.executeScript({ target: { tabId: tab }, world: 'ISOLATED', func: runGuarded, args: [code] })
      .catch((e) => { throw new Error(`${e.message}. ${hint} to let it run here.`); });
    if (r?.error || r?.result?.error) throw new Error(String(r.error || r.result.error));
    if (!r?.result) throw new Error('The browser returned no JavaScript execution result.');
    return r.result.value;
  }
  const [r] = await chrome.userScripts.execute({ target: { tabId: tab }, js: [{ code: `return (${runGuarded})(${JSON.stringify(code)}).then(r => { if (r.error) throw new Error(r.error); return r.value; });` }], world: 'USER_SCRIPT' });
  if (r?.error) throw new Error(r.error);
  return r?.result;
}

export function clickElementInPage(i) {
  const el = document.querySelector(`[data-hive="${i}"]`);
  if (!el) return `There's no element ${i} now: read the page again.`;
  const isFile = (n) => Boolean(n && String(n.tagName || '').toUpperCase() === 'INPUT' && String(n.type || n.getAttribute?.('type') || '').toLowerCase() === 'file');
  const lbl = String(el.tagName || '').toUpperCase() === 'LABEL' ? el : el.closest?.('label');
  const forId = lbl ? (lbl.htmlFor || lbl.getAttribute?.('for') || '') : '';
  const lblTarget = lbl ? (lbl.control || (forId ? document.getElementById?.(forId) : null) || lbl.querySelector?.('input[type="file"]')) : null;
  if (isFile(el) || isFile(lblTarget)) {
    return { error: 'Refused to click a file input or label targeting <input type="file">: OS file pickers are blocked for background browser agents.' };
  }
  if (document.hasFocus()) el.scrollIntoView({ block: 'center' });
  for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup']) {
    el.dispatchEvent(new MouseEvent(t, { bubbles: true, cancelable: true, view: window }));
  }
  el.click();
  return 'Clicked.';
}

export function typePasswordInPage(i, site, password, enter) {
  try {
    const psl2 = new Set(['co.uk', 'org.uk', 'ac.uk', 'gov.uk', 'co.jp', 'ne.jp', 'or.jp', 'com.au', 'net.au', 'org.au', 'com.cn', 'com.br', 'co.in', 'co.nz', 'com.tw', 'com.hk', 'com.sg', 'co.kr', 'com.mx', 'com.za', 'co.za']);
    const norm = (h) => h.toLowerCase().replace(/^www\./, '');
    let exp;
    try { exp = norm(new URL(site.includes('://') ? site : `https://${site}`).hostname); } catch { return { error: 'Invalid login site.' }; }
    const cur = norm(location.hostname), okHost = cur === exp || (exp.split('.').length === 2 && !psl2.has(exp) && cur.endsWith(`.${exp}`));
    if (!['https:', 'http:'].includes(location.protocol) || !okHost) {
      return { error: `Refused to type saved password for ${exp} on tab host ${cur || location.protocol || '(unknown)'}: host mismatch (the tab is not on the requested login site).` };
    }
    const el = document.querySelector(`[data-hive="${i}"]`);
    if (!(el instanceof HTMLInputElement) || el.type !== 'password') return { error: 'Read the page again and select a password field.' };
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, password);
    el.dispatchEvent(typeof InputEvent === 'function' ? new InputEvent('input', { bubbles: true, inputType: 'insertText', data: null }) : new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
    if (enter) {
      const key = (type) => {
        const e = new KeyboardEvent(type, { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true });
        for (const k of ['keyCode', 'which']) Object.defineProperty(e, k, { get: () => 13 });
        el.dispatchEvent(e);
        return e;
      };
      const down = key('keydown');
      key('keyup');
      if (!down.defaultPrevented) el.form?.requestSubmit();
    }
    return { ok: true, text: 'Filled the saved password.' };
  } catch (e) {
    return { error: String(e?.message || e || 'Failed to fill the saved password.') };
  }
}
