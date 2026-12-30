// Generalized Web-Standards Note clipper (selection, semantic post/article, video timestamp, or URL; zero site-specific selectors).
import { api, conf } from './hive.js';
import { inTab } from './dom_actions.js';

export function clipPage(linkUrl) {
  const cleanUrl = (raw) => {
    try {
      const u = new URL(raw || location.href, location.href); if (!/^https?:$/.test(u.protocol)) return '';
      for (const k of [...u.searchParams.keys()]) if (/^(utm_.*|fbclid|gclid|igshid|igsh|si|mc_cid|mc_eid|ref_src|ref_url)$/i.test(k)) u.searchParams.delete(k);
      if (u.hash && !u.hash.startsWith('#t=')) u.hash = '';
      return u.href;
    } catch { return ''; }
  };
  const meta = (s) => document.querySelector(s)?.getAttribute('content')?.trim() || '';
  const ld = Array.from(document.querySelectorAll('script[type="application/ld+json"]')).flatMap((el) => { try { const v = JSON.parse(el.textContent || ''); return Array.isArray(v) ? v : v?.['@graph'] || [v]; } catch { return []; } });
  const sel = String(window.getSelection?.() || '').trim();
  const hovered = Array.from(document.querySelectorAll?.(':hover') || []).reverse().find((n) => n.closest?.('article,[role="article"],[role="listitem"],figure'));
  const focus = (window.getSelection?.()?.anchorNode?.nodeType === 1 ? window.getSelection().anchorNode : window.getSelection?.()?.anchorNode?.parentElement) || document.activeElement?.closest?.('article,[role="article"],[role="listitem"],figure') || hovered || document.querySelector('article,[role="article"],main');
  const item = focus?.closest?.('article,[role="article"],[role="listitem"],figure') || (focus?.matches?.('main') ? focus : null);
  const timeLink = item?.querySelector?.('time')?.closest?.('a[href]')?.href || item?.querySelector?.('a[rel~="bookmark"][href],a[itemprop="url"][href]')?.href;
  const url = cleanUrl(linkUrl || timeLink || document.querySelector('link[rel="canonical"][href]')?.href || meta('meta[property="og:url"]') || location.href);
  const ldAuthor = ld.find((x) => x?.author)?.author;
  const author = (item?.querySelector?.('a[rel~="author"],[itemprop="author"]')?.textContent || (typeof ldAuthor === 'string' ? ldAuthor : ldAuthor?.name) || meta('meta[name="author"],meta[property="article:author"]') || '').trim();
  const media = document.querySelector('video,audio'), sec = media && Number.isFinite(media.currentTime) && media.currentTime >= 1 ? Math.floor(media.currentTime) : 0;
  const media_time = sec ? (sec >= 3600 ? `${Math.floor(sec / 3600)}:${String(Math.floor((sec % 3600) / 60)).padStart(2, '0')}:${String(sec % 60).padStart(2, '0')}` : `${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, '0')}`) : '';
  const itemText = (() => {
    if (!item || sel) return '';
    const clone = item.cloneNode?.(true);
    if (!clone?.querySelectorAll) return (item.innerText || item.textContent || '').trim();
    clone.querySelectorAll('nav,menu,button,[role="toolbar"],[role="menu"],script,style,svg').forEach((n) => n.remove());
    return (clone.innerText || clone.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 600);
  })();
  const pageTitle = (meta('meta[property="og:title"]') || ld.find((x) => x?.headline || x?.name)?.headline || document.title || '').trim();
  const desc = (meta('meta[property="og:description"]') || meta('meta[name="description"]') || '').trim();
  const quote = sel || (item && item.tagName !== 'MAIN' ? itemText : '');
  const body = quote || [pageTitle, desc && desc !== pageTitle ? desc : ''].filter(Boolean).join('\n');
  const clip_kind = sel ? 'highlight' : media_time ? 'media' : (item && item.tagName !== 'MAIN' ? 'post' : 'url');
  const lines = [body.slice(0, 800), [author && `— ${author}`, media_time && `@ ${media_time}`].filter(Boolean).join(' '), url].filter(Boolean);
  return { title: (sel || pageTitle || itemText || url).replace(/\s+/g, ' ').slice(0, 120), text: lines.join('\n'), url, author, quote: quote.slice(0, 800), clip_kind, media_time };
}

export async function saveIdeaClip(tabId, linkUrl = '') {
  const tid = tabId || (await chrome.tabs.query({ active: true, currentWindow: true }))[0]?.id; if (!tid) throw new Error('No active tab to save.');
  const tab = await chrome.tabs.get(tid);
  const clip = (await inTab(tid, clipPage, [linkUrl]).catch(() => null)) || { title: (tab.title || tab.url || '').slice(0, 120), text: [tab.title, tab.url].filter(Boolean).join('\n'), url: tab.url || '', author: '', quote: '', clip_kind: 'url', media_time: '' };
  if (!clip.url && !clip.text) throw new Error('Nothing saveable on this tab.');
  const payload = { kind: 'note', status: 'open', title: clip.title, data: { ...clip, saved_at: Date.now() } }, c = await conf();
  if (c) try { return { ok: true, ...(await api(c, '/api/objects', payload)) }; } catch {}
  const { ideaClipQueue = [] } = await chrome.storage.local.get('ideaClipQueue');
  await chrome.storage.local.set({ ideaClipQueue: [...ideaClipQueue.slice(-49), payload] });
  return { ok: true, queued: true };
}

export async function flushIdeaQueue() {
  const c = await conf(); if (!c) return;
  const { ideaClipQueue = [] } = await chrome.storage.local.get('ideaClipQueue'); if (!ideaClipQueue.length) return;
  const rest = []; for (const item of ideaClipQueue) try { await api(c, '/api/objects', item); } catch { rest.push(item); }
  await chrome.storage.local.set({ ideaClipQueue: rest });
}
