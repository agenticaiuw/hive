#!/usr/bin/env node
// Deterministic zero-dependency Anti-AI-Slop UI verifier (DOM/CSS + static HTML/CSS/JS/Svelte/TSX/Vue/Swift).
// Built-In Universal Anti-AI-Slop Checks (ON BY DEFAULT; safe for both light & dark UIs):
//   nested-borders, density, layout-geometry, interaction
// Configurable Style Pack / Profile Knobs (OFF BY DEFAULT; via --profile <json>, --style-pack <name>, or flags):
//   style-pack (max_bg_luminance, banned_hue_bands, ban_middle_dot, ban_native_select, ban_uppercase_eyebrows, ban_gradients, ban_glows, ban_emoji_sparkles, ban_curved_charts)
// Opt-out: --disable-anti-slop or HIVE_ANTI_SLOP=0.
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { findChrome, launchHeadlessBrowser } from './headless-browser.mjs';

export const CHECK_GROUPS = ['nested-borders', 'density', 'layout-geometry', 'interaction', 'style-pack'];
export const YELLOW_HUE_BAND = Object.freeze({ name: 'yellow', min_hue: 34, max_hue: 68, min_sat: 0.35, min_lum: 0.25, max_lum: 0.85 });
export const DEFAULT_PROFILE = Object.freeze({
  anti_slop: true, max_bg_luminance: null, banned_hue_bands: [], ban_yellow: false,
  ban_middle_dot: false, ban_native_select: false, ban_uppercase_eyebrows: false,
  ban_gradients: false, ban_glows: false, ban_emoji_sparkles: false, ban_curved_charts: false,
  ban_button_arrows: false, ban_zero_padded_markers: false, max_primary_buttons: null,
  max_font_sizes: null, ban_mono_nav: false, ban_unstyled_scrollbars: false,
});
export const STYLE_PACKS = Object.freeze({
  none: Object.freeze({ ...DEFAULT_PROFILE }),
  'obsidian-minimal': Object.freeze({
    ...DEFAULT_PROFILE, max_bg_luminance: 0.05, ban_yellow: true, banned_hue_bands: [YELLOW_HUE_BAND],
    ban_middle_dot: true, ban_native_select: true, ban_uppercase_eyebrows: true, ban_gradients: true,
    ban_glows: true, ban_emoji_sparkles: true, ban_curved_charts: true, ban_button_arrows: true,
    ban_zero_padded_markers: true, max_primary_buttons: 1, max_font_sizes: 5, ban_mono_nav: true, ban_unstyled_scrollbars: true,
  }),
});

const UI_EXT_RE = /\.(?:html|htm|css|js|mjs|jsx|ts|tsx|svelte|vue|swift)$/i;
const VOID_TAGS = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr']);
const CONTAINER_TAGS = new Set(['div', 'section', 'article', 'aside', 'main', 'nav', 'header', 'footer', 'ul', 'ol', 'li', 'dl', 'details', 'figure', 'fieldset', 'form', 'blockquote', 'dialog', 'table']);
const CARD_CLASS_RE = /\b(?:card|panel|box|tile|sheet|modal|dialog|row|list-row|item-card|approval-card|summary-card)\b/i;
const PILL_CLASS_RE = /\b(?:badge|pill|tag|chip)\b/i;
const EMOJI_RE = /[\u{1F300}-\u{1FAFF}\u2728\u2B50\u26A1\u2705\u274C\u274E\u26A0\u2764\uFE0F]/u;
const BARE_CONFIRM_RE = /^(?:ok|confirm|proceed|yes|submit)$/i, ROW_DELETE_BTN_RE = /^(?:[×✕✖]|delete|remove)$/i;
const RAW_JSON_UI_RE = /\{\s*"[^"\n]{1,60}"\s*:\s*(?:"[^"\n]*"|-?\d+(?:\.\d+)?|true|false|null|\[|\{)\s*,\s*"[^"\n]{1,60}"\s*:/;
const AI_BUZZWORD_RE = /\b(?:delve\s+into|tapestry\s+of|unlock\s+the\s+power\s+of|revolutionize\s+your|seamless\s+synergy|elevate\s+your\s+workflow|game-changing|cutting-edge\s+ai-powered)\b/i;
const normGrp = g => (!g || g === 'all') ? 'all' : g === 'ornamentation' ? 'style-pack' : g;
function parseCssBgAlpha(body) {
  const m = String(body || '').match(/(?:^|;)\s*background(?:-color)?\s*:\s*([^;}\n]+)/i), val = m?.[1]?.trim() || '';
  if (!val || /gradient\(/i.test(val) || /\bvar\s*\(/i.test(val)) return null;
  if (/(?:^|\s)transparent(?:\s|!|$)/i.test(val)) return 0;
  const rgba = val.match(/rgba?\(\s*\d+\s*[,\s]\s*\d+\s*[,\s]\s*\d+\s*[,/]\s*([\d.]+)(%?)\s*\)/i);
  if (rgba) return rgba[2] === '%' ? Number(rgba[1]) / 100 : Number(rgba[1]);
  const hx = val.match(/#([0-9a-f]{8}|[0-9a-f]{4})\b/i)?.[1];
  return hx ? parseInt(hx.length === 8 ? hx.slice(6, 8) : hx[3] + hx[3], 16) / 255 : null;
}

export function isAntiSlopDisabled(opts = {}, env = process.env) {
  if (opts.disableAntiSlop === true || opts.profile?.anti_slop === false) return true;
  return /^(?:0|false|off|no)$/i.test(String(env?.HIVE_ANTI_SLOP ?? '').trim());
}
export function resolveProfile(opts = {}, env = process.env) {
  let raw = opts.profile;
  if (typeof raw === 'string' && raw.trim()) raw = raw.trim().startsWith('{') ? JSON.parse(raw) : JSON.parse(fs.readFileSync(path.resolve(raw), 'utf8'));
  const pack = opts.stylePack || raw?.style_pack || raw?.base || 'none';
  if (!STYLE_PACKS[pack]) throw new Error(`Unknown style pack "${pack}". Expected: ${Object.keys(STYLE_PACKS).join(', ')}`);
  const merged = { ...STYLE_PACKS[pack], ...(raw && typeof raw === 'object' ? raw : {}), ...(opts.profileOverrides || {}) };
  const bands = Array.isArray(merged.banned_hue_bands) ? [...merged.banned_hue_bands] : [];
  if (merged.ban_yellow && !bands.some(b => b?.name === 'yellow')) bands.push(YELLOW_HUE_BAND);
  merged.banned_hue_bands = bands;
  merged.anti_slop = !isAntiSlopDisabled({ disableAntiSlop: opts.disableAntiSlop, profile: merged }, env);
  return merged;
}
export const hasActiveStyleKnobs = p => Boolean(p.max_bg_luminance != null || p.banned_hue_bands?.length || p.ban_middle_dot || p.ban_native_select || p.ban_uppercase_eyebrows || p.ban_gradients || p.ban_glows || p.ban_emoji_sparkles || p.ban_curved_charts || p.ban_button_arrows || p.ban_zero_padded_markers || p.max_primary_buttons != null || p.max_font_sizes != null || p.ban_mono_nav || p.ban_unstyled_scrollbars);
function parseHexRgb(hex) {
  const h = String(hex || '').replace(/^#|^0x/i, '');
  if (!/^[0-9a-f]+$/i.test(h)) return null;
  if (h.length === 3) return [parseInt(h[0] + h[0], 16), parseInt(h[1] + h[1], 16), parseInt(h[2] + h[2], 16)];
  return (h.length === 6 || h.length === 8) ? [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16)] : null;
}
const rgbLum = ([r, g, b]) => { const f = v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
function rgbInBand([r, g, b], band) {
  const rn = r / 255, gn = g / 255, bn = b / 255, mx = Math.max(rn, gn, bn), mn = Math.min(rn, gn, bn), d = mx - mn;
  if (d < 1e-6) return false;
  const l = (mx + mn) / 2, s = d / (1 - Math.abs(2 * l - 1));
  let h = mx === rn ? ((gn - bn) / d) % 6 : mx === gn ? (bn - rn) / d + 2 : (rn - gn) / d + 4;
  h = (h * 60 + 360) % 360;
  const lo = band.min_hue ?? 0, hi = band.max_hue ?? 360;
  return (lo <= hi ? (h >= lo && h <= hi) : (h >= lo || h <= hi)) && s >= (band.min_sat ?? 0.35) && l >= (band.min_lum ?? 0.25) && l <= (band.max_lum ?? 0.85);
}

export function buildDeslopDomExpression(opts = {}) {
  const profile = resolveProfile(opts);
  const cfg = { maxCardWords: opts.maxCardWords ?? 90, maxSectionWords: opts.maxSectionWords ?? 140, maxCardElements: opts.maxCardElements ?? 18, maxCardPills: opts.maxCardPills ?? 4, maxViewportControls: opts.maxViewportControls ?? 45, maxCardBorderedBoxes: opts.maxCardBorderedBoxes ?? 5, maxRowLines: opts.maxRowLines ?? 3, badgeRatioThreshold: opts.badgeRatioThreshold ?? 0.5, viewportWidth: opts.width ?? null, profile };
  return `(() => {
    const CFG = ${JSON.stringify(cfg)}, PROF = CFG.profile || {};
    const parseRgb = c => { const m = String(c || '').match(/rgba?\\(\\s*(\\d+),\\s*(\\d+),\\s*(\\d+)(?:,\\s*([\\d.]+))?\\s*\\)/); return m ? [+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]] : null; };
    const relLum = ([r, g, b]) => { const f = v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
    const isChromatic = c => !!c && c[3] >= 0.05 && (Math.max(c[0], c[1], c[2]) - Math.min(c[0], c[1], c[2])) >= 25;
    const matchesBand = (c, b) => { if (!c || c[3] < 0.05) return false; const rn = c[0] / 255, gn = c[1] / 255, bn = c[2] / 255, mx = Math.max(rn, gn, bn), mn = Math.min(rn, gn, bn), d = mx - mn; if (d < 1e-6) return false; const l = (mx + mn) / 2, s = d / (1 - Math.abs(2 * l - 1)); let h = mx === rn ? ((gn - bn) / d) % 6 : mx === gn ? (bn - rn) / d + 2 : (rn - gn) / d + 4; h = (h * 60 + 360) % 360; const lo = b.min_hue ?? 0, hi = b.max_hue ?? 360; return (lo <= hi ? (h >= lo && h <= hi) : (h >= lo || h <= hi)) && s >= (b.min_sat ?? 0.35) && l >= (b.min_lum ?? 0.25) && l <= (b.max_lum ?? 0.85); };
    const vis = el => { if (!el || el.nodeType !== 1) return false; if (el.checkVisibility && !el.checkVisibility({ checkOpacity: false, checkVisibilityCSS: true })) return false; const s = getComputedStyle(el); if (s.display === 'none' || s.visibility === 'hidden') return false; const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; };
    const visOpaque = el => vis(el) && parseFloat(getComputedStyle(el).opacity) > 0.01;
    const tagCls = el => el.tagName.toLowerCase() + (el.id ? '#' + el.id : '') + (typeof el.className === 'string' && el.className.trim() ? '.' + el.className.trim().split(/\\s+/).slice(0, 2).join('.') : '');
    const visSide = (w, st, col) => (parseFloat(w) || 0) >= 0.5 && st && st !== 'none' && st !== 'hidden' && (!parseRgb(col) || parseRgb(col)[3] >= 0.04);
    const sideCnt = s => [visSide(s.borderTopWidth, s.borderTopStyle, s.borderTopColor), visSide(s.borderRightWidth, s.borderRightStyle, s.borderRightColor), visSide(s.borderBottomWidth, s.borderBottomStyle, s.borderBottomColor), visSide(s.borderLeftWidth, s.borderLeftStyle, s.borderLeftColor)].filter(Boolean).length;
    const shadowBorder = s => s.boxShadow && s.boxShadow !== 'none' && s.boxShadow.split(/,(?![^(]*\\))/).some(seg => { const nums = seg.replace(/rgba?\\([^)]*\\)/g, '').match(/-?[\\d.]+px/g) || [], sp = nums.length >= 4 ? parseFloat(nums[3]) : 0, bl = nums.length >= 3 ? parseFloat(nums[2]) : 0, col = parseRgb(seg); return sp >= 0.5 && bl <= 1 && (!col || col[3] >= 0.05); });
    const isBorderedBox = el => visOpaque(el) && !el.matches('input,textarea,select,button,a,code,pre,kbd,hr,svg,img,video,canvas,td,th') && el !== document.body && el !== document.documentElement && (sideCnt(getComputedStyle(el)) >= 3 || shadowBorder(getComputedStyle(el)));
    const isBorderedPill = el => { if (!visOpaque(el) || el.matches('button,input,textarea,select,a,code,pre,kbd')) return false; const r = el.getBoundingClientRect(); return r.height <= 40 && r.width <= 240 && sideCnt(getComputedStyle(el)) >= 3; };
    const isPillLike = sp => { if (!visOpaque(sp) || sp.matches('button,a,input,textarea,select')) return false; if (sp.matches('.badge,.pill,.tag,.chip,[data-badge]')) return true; if (sp.tagName !== 'SPAN') return false; const st = getComputedStyle(sp), bg = parseRgb(st.backgroundColor), rc = sp.getBoundingClientRect(); return (parseFloat(st.borderTopLeftRadius) || 0) >= 6 && rc.height <= 30 && rc.width <= 160 && ((bg && bg[3] >= 0.08) || isBorderedPill(sp)); };

    const allVis = [...document.querySelectorAll('*')].filter(vis), els = allVis.filter(visOpaque);
    const borderedEls = els.filter(el => isBorderedBox(el) || isBorderedPill(el)), borderedSet = new Set(borderedEls), nestedBorders = [];
    for (const el of borderedEls) {
      const chain = [tagCls(el)]; let depth = 0;
      for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) if (borderedSet.has(p)) { depth++; chain.unshift(tagCls(p)); }
      if (depth >= 1) nestedBorders.push({ depth: depth + 1, chain: chain.join(' > ') });
    }
    const borderClutterCards = els.filter(el => el.matches('article,section,dialog,[role=dialog],.card,.panel,[data-card],.approval-card,.modal') && el !== document.body)
      .map(c => ({ el: tagCls(c), borderedBoxes: borderedEls.filter(b => b !== c && c.contains(b)).length })).filter(x => x.borderedBoxes > CFG.maxCardBorderedBoxes);
    const coloredLeftBorders = [], cornerMismatches = [];
    for (const el of els) {
      const s = getComputedStyle(el), blw = parseFloat(s.borderLeftWidth) || 0, btw = parseFloat(s.borderTopWidth) || 0, blRgb = parseRgb(s.borderLeftColor);
      if (blw >= 2 && blw > btw && s.borderLeftStyle !== 'none' && (!blRgb || blRgb[3] >= 0.05)) coloredLeftBorders.push(tagCls(el));
      const outerR = parseFloat(s.borderTopLeftRadius) || 0, padL = parseFloat(s.paddingLeft) || 0, padT = parseFloat(s.paddingTop) || 0, pad = Math.min(padL, padT);
      if (outerR >= 8 && pad >= 4 && el.children.length > 0 && el.children.length <= 8) {
        const pr = el.getBoundingClientRect();
        for (const ch of [...el.children].filter(visOpaque)) {
          if (ch.matches('button,input,select,textarea,a,svg')) continue;
          const innerR = parseFloat(getComputedStyle(ch).borderTopLeftRadius) || 0;
          if (innerR < 2) continue;
          const cr = ch.getBoundingClientRect(), expected = Math.max(0, outerR - pad);
          if (Math.abs(cr.left - (pr.left + padL)) <= 3 && (Math.abs(cr.top - (pr.top + padT)) <= 3 || Math.abs((pr.bottom - parseFloat(s.paddingBottom)) - cr.bottom) <= 3) && Math.abs(innerR - expected) > 4) {
            cornerMismatches.push({ parent: tagCls(el), child: tagCls(ch), outerR: Math.round(outerR), pad: Math.round(pad), innerR: Math.round(innerR), expected: Math.round(expected) });
          }
        }
      }
    }

    const visWords = root => { let t = ''; const w = document.createTreeWalker(root, NodeFilter.SHOW_TEXT); for (let n; (n = w.nextNode()); ) { const p = n.parentElement; if (p && visOpaque(p) && !p.closest('pre,code,script,style')) t += ' ' + n.textContent; } return t.trim().split(/\\s+/).filter(Boolean).length; };
    const denseCards = [], crowdedCards = [], excessivePillContainers = [];
    const checkedCards = els.filter(el => el.matches('article,.card,.panel,[data-card],.approval-card,dialog,[role=dialog],.popover,.tooltip,header,.banner') && el !== document.body);
    for (const c of checkedCards) {
      if (checkedCards.some(o => o !== c && c.contains(o))) continue;
      const words = visWords(c), limit = c.matches('section,main') ? CFG.maxSectionWords : CFG.maxCardWords;
      if (words > limit) denseCards.push({ el: tagCls(c), words, limit });
      const leafEls = [...c.querySelectorAll('*')].filter(e => visOpaque(e) && !e.closest('svg') && (e.matches('button,a,input,select,textarea,img,svg') || [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()))).length;
      if (leafEls > CFG.maxCardElements) crowdedCards.push({ el: tagCls(c), elements: leafEls, limit: CFG.maxCardElements });
      const pillCount = [...c.querySelectorAll('.badge,.pill,.tag,.chip,[data-badge],span')].filter(isPillLike).length;
      if (pillCount > CFG.maxCardPills) excessivePillContainers.push({ el: tagCls(c), pills: pillCount, limit: CFG.maxCardPills });
    }
    const viewportControls = els.filter(el => el.matches('button,a[href],input:not([type=hidden]),select,textarea,[role=button],[role=tab]') && (() => { const r = el.getBoundingClientRect(); return r.top < innerHeight && r.bottom > 0 && r.left < innerWidth && r.right > 0; })()).length;
    const multiLabelInputs = [];
    for (const grp of els.filter(el => el.matches('.field,.form-field,.form-group,.input-group,fieldset,label') || (el.tagName === 'DIV' && el.querySelector(':scope > input:not([type=hidden]):not([type=checkbox]):not([type=radio]), :scope > select, :scope > textarea')))) {
      const inputs = [...grp.querySelectorAll(':scope > input:not([type=hidden]):not([type=checkbox]):not([type=radio]), :scope > select, :scope > textarea')].filter(visOpaque);
      if (inputs.length !== 1) continue;
      const lbls = [...grp.children].filter(ch => ch !== inputs[0] && visOpaque(ch) && !ch.matches('button,svg,input,select,textarea,.error,.field-error,[data-error]') && ch.getAttribute('role') !== 'alert' && (ch.innerText || '').trim().length > 0);
      if (lbls.length > 1) multiLabelInputs.push({ el: tagCls(grp), labels: lbls.length });
    }
    const rowClutter = els.filter(el => el.matches('li,.row,.list-row,.rail-task,.agent,.session')).map(row => {
      const lines = new Set([...row.querySelectorAll('div,p,small,span,h3,h4,strong')].filter(e => visOpaque(e) && [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())).map(e => Math.round(e.getBoundingClientRect().top / 6))).size;
      return lines > CFG.maxRowLines ? { el: tagCls(row), lines } : null;
    }).filter(Boolean);
    const routineBadgeLists = [];
    for (const lg of els.filter(el => el.matches('ul,ol,tbody,.list,.rows,[role=list]'))) {
      const rows = [...lg.children].filter(visOpaque);
      if (rows.length < 3) continue;
      const badged = rows.filter(r => [...r.querySelectorAll('.badge,.pill,.tag,.chip,[data-badge],span')].some(isPillLike)).length;
      if (badged / rows.length >= CFG.badgeRatioThreshold) routineBadgeLists.push({ el: tagCls(lg), badgedRows: badged, totalRows: rows.length });
    }
    const duplicateAdjacent = [], normTxt = t => String(t || '').replace(/\\s+/g, ' ').trim().toLowerCase();
    for (const parent of els.filter(el => el.children.length >= 2)) {
      const kids = [...parent.children].filter(visOpaque);
      for (let i = 1; i < kids.length; i++) {
        const a = kids[i - 1], b = kids[i];
        const okPair = (a.matches('h1,h2,h3,h4,h5,h6,.title,.heading,.section-title') && b.matches('h1,h2,h3,h4,h5,h6,.title,.heading,.section-title')) || (a.matches('.metric,.stat,.kpi,[data-metric]') && b.matches('.metric,.stat,.kpi,[data-metric]'));
        if (okPair && normTxt(a.innerText).length >= 3 && normTxt(a.innerText) === normTxt(b.innerText)) duplicateAdjacent.push({ parent: tagCls(parent), text: (a.innerText || '').trim().slice(0, 40) });
      }
    }
    const tokSet = s => new Set(normTxt(s).replace(/[^a-z0-9\\s]+/g, ' ').split(/\\s+/).filter(w => w.length >= 3));
    const redundantRowSubtitles = [];
    for (const row of els.filter(el => el.matches('.row,.app-row,.list-row,.v5-srow,li'))) {
      const subs = [...row.querySelectorAll('small,.subtitle,.sub')].filter(s => visOpaque(s) && !s.closest('button.btn,.acts,.ov-menu'));
      if (!subs.length) continue;
      const titleEl = row.querySelector('strong,b,.app-row-body > strong') || row.querySelector(':scope > span');
      let titleTxt = '';
      if (titleEl) {
        if (titleEl.tagName === 'SPAN') titleTxt = [...titleEl.childNodes].filter(n => n.nodeType === 3).map(n => n.textContent).join(' ');
        else titleTxt = titleEl.innerText || '';
      }
      const tl = normTxt(titleTxt), tTok = tokSet(tl);
      const pillTxts = [...row.querySelectorAll('.pill,.badge,.tag')].filter(visOpaque).map(p => normTxt(p.innerText)).filter(x => x.length >= 3);
      for (const sub of subs) {
        const sl = normTxt(sub.innerText);
        if (sl.length < 3) continue;
        const dupPill = pillTxts.find(pt => sl === pt || sl.endsWith(' ' + pt) || sl.includes('— ' + pt) || sl.includes('- ' + pt));
        if (dupPill) { redundantRowSubtitles.push({ el: tagCls(row), reason: 'repeats-badge', text: sl.slice(0, 40) }); break; }
        if (tl.length >= 3) {
          const sTok = [...tokSet(sl)];
          const overlap = sTok.length && tTok.size ? sTok.filter(w => tTok.has(w)).length / sTok.length : 0;
          if (sl === tl || (sTok.length <= 5 && overlap >= 0.75)) { redundantRowSubtitles.push({ el: tagCls(row), reason: 'repeats-title', text: sl.slice(0, 40) }); break; }
        }
      }
    }
    const sprawlingDecisionOptions = [];
    for (const opt of els.filter(el => el.matches('.decision-options button,.inline-decision [data-option],.sr-opt'))) {
      const words = normTxt(opt.innerText).split(/\\s+/).filter(Boolean).length;
      const r = opt.getBoundingClientRect();
      const lines = new Set([...opt.querySelectorAll('div,p,small,span,strong,b')].filter(e => visOpaque(e) && [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())).map(e => Math.round(e.getBoundingClientRect().top / 8))).size;
      if (words > 24 || r.height > 88 || lines > 2) sprawlingDecisionOptions.push({ el: tagCls(opt), words, height: Math.round(r.height), lines });
    }

    const overflow = Math.max(0, document.documentElement.scrollWidth - window.innerWidth);
    const OVERLAY_SEL = 'dialog,[role=dialog],[role=menu],[role=tooltip],.popover,.tooltip,.modal,.lightbox,.overlay,.sheet,details > :not(summary)';
    const visRect = el => { const r = el.getBoundingClientRect(); let l = r.left, t = r.top, ri = r.right, b = r.bottom; for (let p = el.parentElement; p && p !== document.documentElement; p = p.parentElement) { const s = getComputedStyle(p); if (/(?:auto|scroll|hidden|clip)/.test(s.overflowX + ' ' + s.overflowY)) { const pr = p.getBoundingClientRect(); l = Math.max(l, pr.left); t = Math.max(t, pr.top); ri = Math.min(ri, pr.right); b = Math.min(b, pr.bottom); } } return { left: l, top: t, right: ri, bottom: b, width: Math.max(0, ri - l), height: Math.max(0, b - t) }; };
    const overlapBoxes = [...document.querySelectorAll('button,a[href],summary,input:not([type=hidden]),textarea,[role=button],[role=tab],.card,.metric,.stat')].filter(el => visOpaque(el) && !el.closest(OVERLAY_SEL)).map(el => ({ el, r: visRect(el) })).filter(x => x.r.width > 1 && x.r.height > 1);
    const severeOverlaps = [];
    for (let i = 0; i < overlapBoxes.length; i++) for (let j = i + 1; j < overlapBoxes.length; j++) {
      const { el: a, r: ra } = overlapBoxes[i], { el: b, r: rb } = overlapBoxes[j];
      if (a.contains(b) || b.contains(a)) continue;
      const ix = Math.max(0, Math.min(ra.right, rb.right) - Math.max(ra.left, rb.left)), iy = Math.max(0, Math.min(ra.bottom, rb.bottom) - Math.max(ra.top, rb.top));
      if (ix > 4 && iy > 4 && (ix * iy) / Math.min(ra.width * ra.height, rb.width * rb.height) > 0.15) severeOverlaps.push(tagCls(a) + ' <> ' + tagCls(b));
    }
    const clippedTexts = [];
    for (const el of els) {
      if (el.matches('script,style,svg,pre,code,input,textarea,select,option') || el.closest('pre,code,svg') || ![...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim().length > 0)) continue;
      const s = getComputedStyle(el), r = el.getBoundingClientRect();
      const offscreen = (r.left < -2 || r.right > innerWidth + 2) && !el.closest('[style*="overflow-x: auto"],[style*="overflow-x:auto"]');
      const clipped = (s.overflowX === 'hidden' || s.overflowX === 'clip' || s.textOverflow === 'ellipsis') && el.scrollWidth > el.clientWidth + 2 && !el.closest('button,a,details,summary,[title],[onclick]');
      if (offscreen || clipped) clippedTexts.push(tagCls(el) + ':' + (el.innerText || '').trim().slice(0, 28));
    }
    const raggedAlignments = [];
    for (const form of els.filter(el => el.matches('form,.form-stack,[data-stack]'))) {
      const items = [...form.querySelectorAll(':scope > label,:scope > input:not([type=hidden]),:scope > textarea,:scope > select,:scope > button,:scope > .field,:scope > .form-field,:scope > div')].filter(visOpaque);
      if (items.length < 3) continue;
      const lefts = items.map(e => Math.round(e.getBoundingClientRect().left)), baseLeft = lefts.slice().sort((a, b) => a - b)[Math.floor(lefts.length / 2)];
      const off = items.filter((_, i) => { const d = Math.abs(lefts[i] - baseLeft); return d >= 2 && d <= 14; });
      if (off.length) raggedAlignments.push({ form: tagCls(form), misaligned: off.map(e => tagCls(e) + '@' + Math.round(e.getBoundingClientRect().left)) });
    }
    const NUM_RE = /^[$€£¥+\\-]?\\s*\\d[\\d,.]*(?:\\s*(?:%|USD|EUR|GBP|kWh))?$/, unalignedNumbers = [];
    for (const tbl of els.filter(el => el.matches('table,.num-list,[data-numeric-list]'))) {
      const cells = [...tbl.querySelectorAll('td,.num,[data-num]')].filter(el => visOpaque(el) && NUM_RE.test((el.innerText || '').trim()));
      if (cells.length < 2) continue;
      const bad = cells.filter(c => { const s = getComputedStyle(c); return !(s.textAlign === 'right' || s.textAlign === 'end' || s.justifyContent === 'flex-end') || !(s.fontVariantNumeric || '').includes('tabular-nums'); });
      if (bad.length) unalignedNumbers.push({ container: tagCls(tbl), count: bad.length });
    }
    const weightShifts = [];
    for (const nav of els.filter(el => el.matches('nav,.tabs,[role=tablist],.nav'))) {
      const kids = [...nav.querySelectorAll('button,a,[role=tab]')].filter(visOpaque), on = kids.filter(k => k.classList.contains('active') || k.classList.contains('on') || k.getAttribute('aria-selected') === 'true' || k.getAttribute('aria-pressed') === 'true'), off = kids.filter(k => !on.includes(k));
      if (on.length && off.length && Math.abs(Math.round(parseFloat(getComputedStyle(on[0]).fontWeight)) - Math.round(parseFloat(getComputedStyle(off[0]).fontWeight))) > 1) weightShifts.push(tagCls(nav));
    }
    const fadeTraps = allVis.filter(el => !el.matches('script,style,meta,link,input,select,textarea,option,[hidden],[aria-hidden="true"],.sr-only,.visually-hidden,.tooltip,[role=tooltip],.popover,[role=menu]') && getComputedStyle(el).pointerEvents !== 'none' && (() => { const s = getComputedStyle(el), r = el.getBoundingClientRect(); return r.width >= 40 && r.height >= 16 && parseFloat(s.opacity) === 0 && (el.innerText || '').trim().length > 0 && /opacity/i.test(s.transitionProperty || s.transition || ''); })()).map(tagCls);
    const visibleModals = els.filter(el => el.matches('dialog[open],[role=dialog],.modal,.v5-modal')).length, stackedToasts = els.filter(el => el.matches('.toast,[role=status].toast,[data-toast]')).length, nonClickableRows = [];
    for (const row of els.filter(el => el.matches('li,.row,.list-row'))) {
      if (row.matches('a,button') || getComputedStyle(row).cursor === 'pointer' || row.hasAttribute('onclick')) continue;
      const acts = [...row.querySelectorAll('a,button')].filter(visOpaque);
      if (acts.length === 1 && row.getBoundingClientRect().width > 180 && acts[0].getBoundingClientRect().width / row.getBoundingClientRect().width < 0.3) nonClickableRows.push(tagCls(row));
    }
    const isDomExempt = el => { if (!el) return false; if (el.closest?.('[data-rule-exempt]')) return true; for (let s = el.previousSibling; s; s = s.previousSibling) { if (s.nodeType === 8 && /@rule-exempt\\b/i.test(s.nodeValue || '')) return true; if (s.nodeType === 1 || (s.nodeType === 3 && s.textContent.trim())) break; } return false; };
    const BARE_CONF_DOM_RE = /^(?:ok|confirm|proceed|yes|submit)$/i, ROW_DEL_DOM_RE = /^(?:[×✕✖]|delete|remove)$/i;
    const CONF_SCOPE = 'dialog[open],[role=dialog],[role=alertdialog],[aria-modal="true"],.modal,.v5-modal,.confirm-card,.confirm-modal,.confirm-dialog,.confirm-acts,.modal-actions,[data-confirm-modal]';
    const bareConfirmLabels = els.filter(el => !isDomExempt(el) && el.matches('button,[role=button],input[type=submit],input[type=button]') && (el.closest(CONF_SCOPE) || el.matches('[data-confirm],[data-act="go"],.confirm-btn'))).map(btn => ({ el: tagCls(btn), label: (btn.tagName === 'INPUT' ? (btn.value || '') : (btn.innerText || btn.textContent || '')).replace(/\\s+/g, ' ').trim() })).filter(x => BARE_CONF_DOM_RE.test(x.label));
    const repeatedRowDeletes = [];
    for (const lg of els.filter(el => !isDomExempt(el) && el.matches('ul,ol,tbody,.list,.rows,[role=list],.v5-flat-list,table') && !(el.tagName === 'TABLE' && el.querySelector('tbody')))) {
      const rows = [...lg.children].filter(ch => visOpaque(ch) && ch.matches('li,tr,.row,.list-row,.v5-srow,.item,[role=listitem],[role=row],div'));
      const delRows = rows.length >= 3 ? rows.filter(r => !isDomExempt(r) && [...r.querySelectorAll('button,[role=button]')].some(b => { if (!visOpaque(b) || b.closest('[role=menu],.ov-pop')) return false; const txt = (b.innerText || b.textContent || '').replace(/\\s+/g, ' ').trim(), aria = (b.getAttribute('aria-label') || b.getAttribute('title') || '').trim(); return ROW_DEL_DOM_RE.test(txt) || (/^(?:delete|remove)\\b/i.test(aria) && (!txt || /^[×✕✖🗑]$/.test(txt))); })).length : 0;
      if (delRows >= 3) repeatedRowDeletes.push({ el: tagCls(lg), count: delRows, total: rows.length });
    }
    const elIdCls = el => (el.id || '') + ' ' + (typeof el.className === 'string' ? el.className : ''), transparentModals = [];
    for (const el of els.filter(el => !isDomExempt(el) && el.matches('dialog[open],[role=dialog],[role=alertdialog],[aria-modal="true"],.modal,.v5-modal,.confirm-card,.confirm-modal,.confirm-dialog') && !/lightbox|\\blb\\b/i.test(elIdCls(el)))) {
      const s = getComputedStyle(el), bg = parseRgb(s.backgroundColor), alpha = bg ? bg[3] : 0;
      if (alpha < 0.85 && (!s.backgroundImage || s.backgroundImage === 'none')) {
        const r = el.getBoundingClientRect(), hasOpaqueChild = r.width >= innerWidth * 0.9 && r.height >= innerHeight * 0.9 && [...el.children].some(ch => { if (!visOpaque(ch)) return false; const cb = parseRgb(getComputedStyle(ch).backgroundColor); return cb && cb[3] >= 0.85; });
        if (!hasOpaqueChild) transparentModals.push({ el: tagCls(el), alpha: +alpha.toFixed(2), reason: 'surface' });
        else if (alpha < 0.15 && (!s.backdropFilter || s.backdropFilter === 'none')) transparentModals.push({ el: tagCls(el), alpha: +alpha.toFixed(2), reason: 'scrim' });
      }
    }
    for (const el of els.filter(el => !isDomExempt(el) && el.matches('.backdrop,.v5-backdrop,.modal-backdrop,.confirm-scrim,.dialog-backdrop,.scrim,.v5-scrim,[data-backdrop],[data-scrim]') && !/ctx|context-?menu|menu-scrim|popover-scrim/i.test(elIdCls(el)))) {
      const s = getComputedStyle(el), r = el.getBoundingClientRect(), bg = parseRgb(s.backgroundColor), alpha = bg ? bg[3] : 0;
      if ((s.position === 'fixed' || s.position === 'absolute') && r.width >= innerWidth * 0.7 && r.height >= innerHeight * 0.7 && alpha < 0.15 && (!s.backdropFilter || s.backdropFilter === 'none')) transparentModals.push({ el: tagCls(el), alpha: +alpha.toFixed(2), reason: 'scrim' });
    }
    const disabledPointerCursors = els.filter(el => !isDomExempt(el) && el.matches('button:disabled,input[type=button]:disabled,input[type=submit]:disabled,button[aria-disabled="true"],[role=button][aria-disabled="true"]') && getComputedStyle(el).cursor === 'pointer').map(tagCls);
    const MOBILE_KBD_RE = /\\b(?:shift\\s*\\+\\s*enter|press\\s+enter|cmd\\s*\\+\\s*enter|command\\s*\\+\\s*enter|ctrl\\s*\\+\\s*enter|enter\\s+to\\s+send|shift\\s*\\+\\s*return)\\b|⌘\\s*\\+?\\s*enter/i;
    const RAW_JSON_DOM_RE = /\\{\\s*"[^"\\n]{1,60}"\\s*:\\s*(?:"[^"\\n]*"|-?\\d+(?:\\.\\d+)?|true|false|null|\\[|\\{)\\s*,\\s*"[^"\\n]{1,60}"\\s*:/;
    const AI_BUZZ_DOM_RE = /\\b(?:delve\\s+into|tapestry\\s+of|unlock\\s+the\\s+power\\s+of|revolutionize\\s+your|seamless\\s+synergy|elevate\\s+your\\s+workflow|game-changing|cutting-edge\\s+ai-powered)\\b/i;
    const isMobileVp = Math.min(window.innerWidth || 9999, window.visualViewport?.width || 9999, CFG.viewportWidth || 9999) <= 768;
    const mobileKeyboardHints = isMobileVp ? els.filter(el => el.matches('input,textarea') && !isDomExempt(el)).map(el => { const hm = String(el.placeholder || '').match(MOBILE_KBD_RE); return hm ? tagCls(el) + ':' + hm[0] : ''; }).filter(Boolean) : [];
    const rawJsonInUi = [], aiBuzzwordCopy = [];

    // Style-pack metrics (enforced only when enabled in profile)
    const bgLum = +relLum(parseRgb(getComputedStyle(document.body).backgroundColor) || [255, 255, 255, 1]).toFixed(4);
    const rawSelects = els.filter(el => el.tagName === 'SELECT').length;
    const unstyledScrollbars = els.filter(el => el !== document.body && el !== document.documentElement && !el.matches('textarea,pre,code') && /(?:auto|scroll)/.test(getComputedStyle(el).overflowY) && el.scrollHeight > el.clientHeight + 8 && getComputedStyle(el).scrollbarWidth === 'auto').map(tagCls);
    const EMOJI_DOM_RE = /[\\u{1F300}-\\u{1FAFF}\\u2728\\u2B50\\u26A1\\u2705\\u274C\\u274E\\u26A0\\u2764\\uFE0F]/u;
    const bannedHueHits = [], decorativeGradients = [], chromaticGlows = [], bezelChrome = [], gridBackgrounds = [], pulsingDots = [];
    const emojiIcons = [], sparkleIcons = [], uppercaseEyebrows = [], unusualGlyphs = [], buttonArrows = [], zeroPaddedMarkers = [], fontSizeSet = new Set(), primaryButtons = [], monoControls = [], svgChartViolations = [];
    const tw = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n; (n = tw.nextNode()); ) {
      const p = n.parentElement;
      if (!p || !visOpaque(p) || p.closest('pre,code,script,style')) continue;
      const t = n.textContent || '';
      if (EMOJI_DOM_RE.test(t)) emojiIcons.push(tagCls(p) + ':' + t.trim().slice(0, 32));
      if (/[¶§]/.test(t) || /\\s[·|]\\s/.test(t)) unusualGlyphs.push(tagCls(p) + ':' + t.trim().slice(0, 32));
      if (!isDomExempt(p) && !p.closest('textarea')) {
        if (isMobileVp) { const km = t.match(MOBILE_KBD_RE); if (km) mobileKeyboardHints.push(tagCls(p) + ':' + km[0]); }
        if (RAW_JSON_DOM_RE.test(t)) rawJsonInUi.push(tagCls(p) + ':' + t.trim().slice(0, 48));
        const bm = t.match(AI_BUZZ_DOM_RE);
        if (bm) aiBuzzwordCopy.push(tagCls(p) + ':' + bm[0]);
      }
    }
    const bands = Array.isArray(PROF.banned_hue_bands) ? PROF.banned_hue_bands : [];
    for (const el of els) {
      const s = getComputedStyle(el), cls = typeof el.className === 'string' ? el.className : '', bgImg = s.backgroundImage || '';
      if (bands.length) for (const colStr of [s.color, s.backgroundColor, s.borderTopColor, s.borderLeftColor]) { const rgb = parseRgb(colStr), hit = rgb && bands.find(b => matchesBand(rgb, b)); if (hit) { bannedHueHits.push(tagCls(el) + ':' + (hit.name || 'hue')); break; } }
      if ((el.tagName !== 'INPUT' || el.type !== 'range') && /(?:repeating-)?(?:linear|radial|conic)-gradient\\(/i.test(bgImg)) {
        if (/repeating-linear-gradient/i.test(bgImg) || ((bgImg.match(/linear-gradient\\(/gi) || []).length >= 2 && /\\d+px\\s+\\d+px/.test(s.backgroundSize || ''))) gridBackgrounds.push(tagCls(el)); else decorativeGradients.push(tagCls(el));
      }
      if (el.tagName === 'SVG' && el.querySelector('pattern line, pattern path, pattern rect') && el.getBoundingClientRect().width >= 200 && el.getBoundingClientRect().height >= 120) gridBackgrounds.push(tagCls(el));
      if (s.boxShadow && s.boxShadow !== 'none' && !el.matches(':focus,:focus-visible,:focus-within')) {
        if (/\\binset\\b/i.test(s.boxShadow)) bezelChrome.push(tagCls(el));
        for (const m of s.boxShadow.matchAll(/rgba?\\(\\s*(\\d+),\\s*(\\d+),\\s*(\\d+)(?:,\\s*([\\d.]+))?\\s*\\)/g)) if (isChromatic([+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]])) { chromaticGlows.push(tagCls(el)); break; }
      }
      if ((el.classList.contains('fx-pulse') || /\\b(?:dot|status|live|indicator)\\b/i.test(cls)) && (el.classList.contains('fx-pulse') || [s.animationName, getComputedStyle(el, '::before').animationName, getComputedStyle(el, '::after').animationName].some(a => a && a !== 'none' && /pulse/i.test(a)))) pulsingDots.push(tagCls(el));
      if (/sparkle|wand\\.and\\.stars/i.test(cls + ' ' + (el.getAttribute('data-icon') || '') + ' ' + (el.getAttribute('aria-label') || ''))) sparkleIcons.push(tagCls(el));
      if (s.textTransform === 'uppercase' && !el.matches('kbd,.kbd') && [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()) && (el.innerText || '').trim().length > 3 && (el.innerText || '').trim().length <= 48) uppercaseEyebrows.push(tagCls(el) + ':' + (el.innerText || '').trim().slice(0, 28));
      if (el.matches('span,div,small,h2,h3,h4') && !el.closest('ol,table,time,code,pre') && /^0[1-9]$/.test([...el.childNodes].filter(n => n.nodeType === 3).map(n => n.textContent).join('').trim())) zeroPaddedMarkers.push(tagCls(el));
      if (el.tagName === 'BUTTON' && /(?:→|->|➜|➔)\\s*$/.test((el.innerText || '').trim())) buttonArrows.push(tagCls(el));
      if (el.matches('button,a.btn,a.button,[role=button]') && !el.closest('nav,header')) { const bg = parseRgb(s.backgroundColor), fg = parseRgb(s.color); if (el.matches('.primary,.btn-primary,[data-primary],button[type=submit]') || (bg && fg && bg[3] >= 0.85 && (Math.abs(bg[0] - fg[0]) + Math.abs(bg[1] - fg[1]) + Math.abs(bg[2] - fg[2]) > 350) && isChromatic(bg))) primaryButtons.push(tagCls(el)); }
      if (!el.closest('pre,code,kbd,svg') && ([...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()) || el.matches('input:not([type=hidden]):not([type=checkbox]):not([type=radio]),textarea'))) fontSizeSet.add(Math.round(parseFloat(s.fontSize) * 2) / 2);
      if (el.matches('nav button,nav a,[role=tab],[role=menuitem],.tab,.menu-item') && /mono|courier|menlo|consolas/i.test(s.fontFamily)) monoControls.push(tagCls(el));
      if (el.matches('svg.chart,[data-chart] svg,svg[data-chart]') && (el.querySelector('linearGradient,radialGradient') || [...el.querySelectorAll('path')].some(p => /[CSQ]/i.test(p.getAttribute('d') || '')))) svgChartViolations.push(tagCls(el));
    }
    return {
      nestedBorders, borderClutterCards, coloredLeftBorders, cornerMismatches,
      denseCards, crowdedCards, excessivePillContainers, viewportControls, multiLabelInputs, rowClutter, routineBadgeLists, duplicateAdjacent, redundantRowSubtitles, sprawlingDecisionOptions, repeatedRowDeletes, rawJsonInUi, aiBuzzwordCopy,
      overflow, severeOverlaps, clippedTexts, raggedAlignments, unalignedNumbers, weightShifts, fadeTraps,
      nestedModals: visibleModals > 1, visibleModals, stackedToasts, nonClickableRows, bareConfirmLabels, transparentModals, disabledPointerCursors, mobileKeyboardHints,
      bgLum, bannedHueHits, rawSelects, unusualGlyphs, uppercaseEyebrows, decorativeGradients, gridBackgrounds,
      chromaticGlows, bezelChrome, pulsingDots, emojiIcons, sparkleIcons, svgChartViolations, buttonArrows,
      zeroPaddedMarkers, primaryButtons, fontSizes: [...fontSizeSet].sort((a, b) => a - b), monoControls, unstyledScrollbars, cfg: CFG,
    };
  })()`;
}

export function collectDomViolations(m, group = 'all', opts = {}) {
  const gSel = normGrp(group), p = resolveProfile({ ...opts, profile: opts.profile ?? m?.cfg?.profile }), v = [];
  const add = (source, grp, code, msg) => { if (gSel === 'all' || gSel === grp) v.push({ source, group: grp, code, message: msg }); };
  if (p.anti_slop) {
    if (m.nestedBorders?.length) add('anti-slop', 'nested-borders', 'nested-border-depth', `${m.nestedBorders.length} nested bordered container(s): ${m.nestedBorders.slice(0, 4).map(x => `depth=${x.depth} [${x.chain}]`).join('; ')}`);
    if (m.borderClutterCards?.length) add('anti-slop', 'nested-borders', 'border-clutter-density', `excessive bordered boxes: ${m.borderClutterCards.map(x => `${x.el}(${x.borderedBoxes})`).join(', ')}`);
    if (m.coloredLeftBorders?.length) add('anti-slop', 'nested-borders', 'colored-left-border', `left-border accent bar(s): ${m.coloredLeftBorders.join(', ')}`);
    if (m.cornerMismatches?.length) add('anti-slop', 'nested-borders', 'concentric-corners', `non-concentric nested radii: ${m.cornerMismatches.map(x => `${x.parent}>${x.child}`).join('; ')}`);
    if (m.denseCards?.length) add('anti-slop', 'density', 'card-word-bloat', `word budget exceeded: ${m.denseCards.map(x => `${x.el}(${x.words}w>${x.limit}w)`).join(', ')}`);
    if (m.crowdedCards?.length) add('anti-slop', 'density', 'card-element-bloat', `element count exceeded: ${m.crowdedCards.map(x => `${x.el}(${x.elements}>${x.limit})`).join(', ')}`);
    if (m.excessivePillContainers?.length) add('anti-slop', 'density', 'excessive-pills', `excessive pills: ${m.excessivePillContainers.map(x => `${x.el}(${x.pills}>${x.limit})`).join(', ')}`);
    if (m.viewportControls > (m.cfg?.maxViewportControls ?? 45)) add('anti-slop', 'density', 'viewport-control-bloat', `${m.viewportControls} interactive controls above fold`);
    if (m.multiLabelInputs?.length) add('anti-slop', 'density', 'input-multi-label', `multi-label inputs: ${m.multiLabelInputs.map(x => x.el).join(', ')}`);
    if (m.rowClutter?.length) add('anti-slop', 'density', 'row-line-clutter', `list row lines exceeded: ${m.rowClutter.map(x => `${x.el}(${x.lines})`).join(', ')}`);
    if (m.routineBadgeLists?.length) add('anti-slop', 'density', 'routine-badge-ratio', `badges on >=50% of rows: ${m.routineBadgeLists.map(x => `${x.el}(${x.badgedRows}/${x.totalRows})`).join(', ')}`);
    if (m.duplicateAdjacent?.length) add('anti-slop', 'density', 'duplicate-adjacent-content', `duplicate adjacent headings/metrics: ${m.duplicateAdjacent.slice(0, 4).map(x => `"${x.text}"`).join(', ')}`);
    if (m.redundantRowSubtitles?.length) add('anti-slop', 'density', 'redundant-row-subtitle', `redundant row subtitle(s): ${m.redundantRowSubtitles.slice(0, 4).map(x => `${x.el}(${x.reason}:"${x.text}")`).join(', ')}`);
    if (m.sprawlingDecisionOptions?.length) add('anti-slop', 'density', 'sprawling-decision-options', `sprawling multi-line decision option(s): ${m.sprawlingDecisionOptions.slice(0, 4).map(x => `${x.el}(${x.words}w,${x.height}px,${x.lines}L)`).join(', ')}`);
    if (m.repeatedRowDeletes?.length) add('anti-slop', 'density', 'repeated-row-delete', `repeated inline row delete buttons (>=3 rows): ${m.repeatedRowDeletes.slice(0, 4).map(x => `${x.el}(${x.count}/${x.total})`).join(', ')}`);
    if (m.rawJsonInUi?.length) add('anti-slop', 'density', 'raw-json-in-ui', `raw JSON object rendered outside <pre>/<code>: ${m.rawJsonInUi.slice(0, 4).join(', ')}`);
    if (m.aiBuzzwordCopy?.length) add('anti-slop', 'density', 'ai-buzzword-copy', `AI-slop marketing buzzword in UI copy: ${m.aiBuzzwordCopy.slice(0, 4).join(', ')}`);
    if (m.overflow > 1) add('anti-slop', 'layout-geometry', 'horizontal-overflow', `horizontal viewport overflow ${m.overflow}px`);
    if (m.severeOverlaps?.length) add('anti-slop', 'layout-geometry', 'severe-overlap', `severe element overlap(s): ${m.severeOverlaps.slice(0, 4).join('; ')}`);
    if (m.clippedTexts?.length) add('anti-slop', 'layout-geometry', 'clipped-text', `off-screen/clipped text: ${m.clippedTexts.slice(0, 4).join(', ')}`);
    if (m.raggedAlignments?.length) add('anti-slop', 'layout-geometry', 'ragged-alignment', `ragged left-edge alignment: ${m.raggedAlignments.map(x => x.form).join(', ')}`);
    if (m.unalignedNumbers?.length) add('anti-slop', 'layout-geometry', 'unaligned-numbers', `numeric column missing right-align/tabular-nums: ${m.unalignedNumbers.map(x => x.container).join(', ')}`);
    if (m.weightShifts?.length) add('anti-slop', 'layout-geometry', 'weight-shift-selection', `active tab font-weight shift: ${m.weightShifts.join(', ')}`);
    if (m.fadeTraps?.length) add('anti-slop', 'layout-geometry', 'scroll-fade-trap', `in-viewport opacity:0 fade trap: ${m.fadeTraps.join(', ')}`);
    if (m.nestedModals) add('anti-slop', 'interaction', 'nested-modals', `${m.visibleModals} modal dialogs open simultaneously`);
    if (m.stackedToasts >= 2) add('anti-slop', 'interaction', 'stacked-toasts', `${m.stackedToasts} simultaneous toast notifications stacked`);
    if (m.nonClickableRows?.length) add('anti-slop', 'interaction', 'non-clickable-row', `non-clickable list row(s): ${m.nonClickableRows.slice(0, 4).join(', ')}`);
    if (m.bareConfirmLabels?.length) add('anti-slop', 'interaction', 'bare-confirm-label', `bare confirm button label without Verb+Target: ${m.bareConfirmLabels.slice(0, 4).map(x => `${x.el}("${x.label}")`).join(', ')}`);
    if (m.transparentModals?.length) add('anti-slop', 'interaction', 'transparent-modal-backdrop', `transparent/low-alpha modal surface or scrim: ${m.transparentModals.slice(0, 4).map(x => `${x.el}(${x.reason},a=${x.alpha})`).join(', ')}`);
    if (m.disabledPointerCursors?.length) add('anti-slop', 'interaction', 'disabled-pointer-cursor', `disabled control using cursor:pointer: ${m.disabledPointerCursors.slice(0, 4).join(', ')}`);
    if (m.mobileKeyboardHints?.length) add('anti-slop', 'interaction', 'mobile-keyboard-hint', `desktop keyboard shortcut hint visible on mobile viewport (<=768px): ${m.mobileKeyboardHints.slice(0, 4).join(', ')}`);
  }
  if (p.max_bg_luminance != null && m.bgLum > p.max_bg_luminance) add('style-pack', 'style-pack', 'bg-luminance-cap', `bg luminance ${m.bgLum} > ${p.max_bg_luminance}`);
  if (p.banned_hue_bands?.length && m.bannedHueHits?.length) add('style-pack', 'style-pack', 'banned-color-hue', `banned hue color(s): ${m.bannedHueHits.slice(0, 5).join(', ')}`);
  if (p.ban_middle_dot && m.unusualGlyphs?.length) add('style-pack', 'style-pack', 'middle-dot-separator', `banned separator glyph: ${m.unusualGlyphs.slice(0, 4).join(', ')}`);
  if (p.ban_native_select && m.rawSelects > 0) add('style-pack', 'style-pack', 'raw-select', `${m.rawSelects} native <select> element(s)`);
  if (p.ban_uppercase_eyebrows && m.uppercaseEyebrows?.length) add('style-pack', 'style-pack', 'uppercase-eyebrow', `uppercase eyebrow(s): ${m.uppercaseEyebrows.slice(0, 4).join(', ')}`);
  if (p.ban_gradients && m.decorativeGradients?.length) add('style-pack', 'style-pack', 'decorative-gradient', `decorative gradient(s): ${m.decorativeGradients.join(', ')}`);
  if (p.ban_gradients && m.gridBackgrounds?.length) add('style-pack', 'style-pack', 'grid-background', `grid background(s): ${m.gridBackgrounds.join(', ')}`);
  if (p.ban_glows && m.chromaticGlows?.length) add('style-pack', 'style-pack', 'chromatic-glow', `chromatic glow(s): ${m.chromaticGlows.join(', ')}`);
  if (p.ban_glows && m.bezelChrome?.length) add('style-pack', 'style-pack', 'bezel-chrome', `inset bezel shadow(s): ${m.bezelChrome.join(', ')}`);
  if (p.ban_glows && m.pulsingDots?.length) add('style-pack', 'style-pack', 'pulsing-dot', `pulsing status dot(s): ${m.pulsingDots.join(', ')}`);
  if (p.ban_emoji_sparkles && m.emojiIcons?.length) add('style-pack', 'style-pack', 'emoji-icon', `emoji in UI chrome: ${m.emojiIcons.slice(0, 4).join(', ')}`);
  if (p.ban_emoji_sparkles && m.sparkleIcons?.length) add('style-pack', 'style-pack', 'sparkle-icon', `sparkle/wand icon(s): ${m.sparkleIcons.join(', ')}`);
  if (p.ban_curved_charts && m.svgChartViolations?.length) add('style-pack', 'style-pack', 'curved-or-gradient-chart', `curved/gradient chart: ${m.svgChartViolations.join(', ')}`);
  if (p.ban_button_arrows && m.buttonArrows?.length) add('style-pack', 'style-pack', 'button-arrow', `button arrow(s): ${m.buttonArrows.join(', ')}`);
  if (p.ban_zero_padded_markers && m.zeroPaddedMarkers?.length) add('style-pack', 'style-pack', 'zero-padded-marker', `zero-padded marker(s): ${m.zeroPaddedMarkers.join(', ')}`);
  if (p.max_primary_buttons != null && (m.primaryButtons?.length || 0) > p.max_primary_buttons) add('style-pack', 'style-pack', 'multiple-primary-buttons', `${m.primaryButtons.length} primary buttons (max ${p.max_primary_buttons})`);
  if (p.max_font_sizes != null && (m.fontSizes?.length || 0) > p.max_font_sizes) add('style-pack', 'style-pack', 'font-size-budget', `${m.fontSizes.length} font sizes (>${p.max_font_sizes})`);
  if (p.ban_mono_nav && m.monoControls?.length) add('style-pack', 'style-pack', 'mono-nav-control', `monospace nav control(s): ${m.monoControls.join(', ')}`);
  if (p.ban_unstyled_scrollbars && m.unstyledScrollbars?.length) add('style-pack', 'style-pack', 'unstyled-scrollbar', `default OS scrollbar(s): ${m.unstyledScrollbars.join(', ')}`);
  return v;
}

export async function auditDeslopUrl(target, opts = {}) {
  const profile = resolveProfile(opts);
  if (!profile.anti_slop && !hasActiveStyleKnobs(profile)) return { target, mode: 'dom', skipped: true, reason: 'anti-slop disabled', metrics: null, violations: [] };
  const chromePath = opts.chromePath || findChrome();
  if (!chromePath) throw new Error('headless Chromium not found');
  const isUrl = /^https?:\/\//i.test(target);
  let server = null, url = target;
  if (!isUrl) {
    const abs = path.resolve(target);
    const html = fs.readFileSync(abs, 'utf8');
    const dir = path.dirname(abs);
    const MIME = { '.html': 'text/html; charset=utf-8', '.css': 'text/css', '.js': 'application/javascript', '.svg': 'image/svg+xml', '.png': 'image/png', '.json': 'application/json' };
    server = http.createServer((req, res) => {
      const p = new URL(req.url, 'http://127.0.0.1').pathname;
      if (p === '/' || p === '/index.html') { res.writeHead(200, { 'Content-Type': MIME['.html'] }); return res.end(html); }
      const fp = path.join(dir, p.replace(/^\//, ''));
      if (fs.existsSync(fp) && fs.statSync(fp).isFile()) { res.writeHead(200, { 'Content-Type': MIME[path.extname(fp)] || 'application/octet-stream' }); return res.end(fs.readFileSync(fp)); }
      res.writeHead(404); res.end('not found');
    });
    await new Promise(r => server.listen(0, '127.0.0.1', r));
    url = `http://127.0.0.1:${server.address().port}/`;
  }
  let browser = null, ws = null;
  try {
    browser = await launchHeadlessBrowser({ chromePath, prefix: 'hive-deslop-verify', startupTimeoutMs: 30_000 });
    const targets = await (await fetch(browser.wsUrl.replace(/^ws:/, 'http:').replace(/\/devtools\/.*/, '/json/list'))).json();
    ws = new WebSocket(targets.find(t => t.type === 'page').webSocketDebuggerUrl);
    await new Promise((resolve, reject) => { ws.addEventListener('open', resolve, { once: true }); ws.addEventListener('error', reject, { once: true }); });
    let seq = 1, onLoad = null; const pend = new Map();
    ws.addEventListener('message', ev => {
      const m = JSON.parse(ev.data);
      if (m.method === 'Page.loadEventFired' && onLoad) { const fn = onLoad; onLoad = null; fn(); }
      if (m.id && pend.has(m.id)) { const p = pend.get(m.id); pend.delete(m.id); m.error ? p.reject(new Error(m.error.message)) : p.resolve(m.result); }
    });
    const cdp = (method, params = {}) => new Promise((resolve, reject) => { const id = seq++; pend.set(id, { resolve, reject }); ws.send(JSON.stringify({ id, method, params })); });
    await cdp('Page.enable'); await cdp('Runtime.enable');
    await cdp('Emulation.setDeviceMetricsOverride', { width: opts.width || 1280, height: opts.height || 800, deviceScaleFactor: 2, mobile: Boolean(opts.mobile) });
    const loaded = new Promise(r => { const t = setTimeout(() => { onLoad = null; r(); }, opts.loadTimeoutMs ?? 8_000); onLoad = () => { clearTimeout(t); r(); }; });
    await cdp('Page.navigate', { url });
    await loaded;
    await new Promise(r => setTimeout(r, opts.waitMs ?? 250));
    const metrics = (await cdp('Runtime.evaluate', { returnByValue: true, expression: buildDeslopDomExpression({ ...opts, profile }) })).result?.value;
    return { target, mode: 'dom', metrics, violations: collectDomViolations(metrics, opts.check || 'all', { ...opts, profile }) };
  } finally {
    if (browser) await browser.close({ ws });
    else { try { ws?.close(); } catch {} }
    if (server) server.close();
  }
}

function extractBorderedCssClasses(cssText) {
  const classes = new Set();
  const clean = cssText.replace(/\/\*[\s\S]*?\*\//g, '');
  for (const m of clean.matchAll(/([^{}]+)\{([^{}]+)\}/g)) {
    const sel = m[1], body = m[2];
    const hasFullBorder = /(?:^|;)\s*border\s*:\s*(?!0(?:\s*;|$)|none\b)[^;]*\d+(?:\.\d+)?px/i.test(body)
      || /(?:^|;)\s*box-shadow\s*:\s*[^;]*\b0\s+0\s+0\s+[1-9]/i.test(body);
    if (!hasFullBorder) continue;
    for (const cm of sel.matchAll(/\.([A-Za-z_][A-Za-z0-9_-]*)/g)) classes.add(cm[1]);
  }
  return classes;
}

function elementHasInlineFullBorder(attrs, borderedClasses) {
  const styleM = attrs.match(/\bstyle\s*=\s*(?:"([^"]*)"|'([^']*)')/i);
  const style = styleM ? (styleM[1] || styleM[2] || '') : '';
  if (/(?:^|;)\s*border\s*:\s*(?!0(?:\s*;|$)|none\b)[^;]*\d+(?:\.\d+)?px/i.test(style)) return true;
  const clsM = attrs.match(/\bclass(?:Name)?\s*=\s*(?:"([^"]*)"|'([^']*)')/i);
  const clsList = (clsM ? (clsM[1] || clsM[2] || '') : '').split(/\s+/).filter(Boolean);
  for (const c of clsList) {
    if (borderedClasses.has(c)) return true;
    if (/^(?:border|border-[1248]|ring|ring-[124])$/.test(c)) return true;
  }
  return false;
}

const NON_CONTENT_OPACITY_TAGS = new Set([
  'input', 'select', 'textarea', 'option', 'script', 'style', 'meta', 'link',
  'img', 'svg', 'canvas', 'video', 'audio', 'iframe', 'source', 'track',
  'hr', 'br', 'wbr', 'template', 'noscript',
]);
const UTILITY_HIDDEN_CLASS_RE = /\b(?:sr-only|visually-hidden|tooltip|popover|menu|dropdown|backdrop|overlay)\b/i;
const UTILITY_HIDDEN_ROLE_RE = /\brole\s*=\s*["'](?:tooltip|menu|listbox|presentation|none)["']/i;

function getAttr(attrs, name) {
  const re = new RegExp(`\\b${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s"'>]+))`, 'i');
  const m = attrs.match(re);
  return m ? (m[1] ?? m[2] ?? m[3] ?? '') : '';
}

function hasRuleExemptComment(sourceLines, lineNo) {
  const cur = sourceLines[lineNo - 1] || '';
  const prev = sourceLines[lineNo - 2] || '';
  return /@rule-exempt\b/i.test(cur) || /@rule-exempt\b/i.test(prev);
}

function isHiddenFormOrUtilityControl(attrs, sourceLines, lineNo) {
  if (hasRuleExemptComment(sourceLines, lineNo)) return true;
  if (/(?:^|\s)hidden(?:\s*=|\s|$)/i.test(attrs)) return true;
  if (/\baria-hidden\s*=\s*["']?true["']?/i.test(attrs)) return true;
  const cls = getAttr(attrs, 'class') || getAttr(attrs, 'className');
  if (/\b(?:sr-only|visually-hidden)\b/i.test(cls)) return true;
  const style = getAttr(attrs, 'style');
  if (/(?:^|;)\s*(?:display\s*:\s*none|visibility\s*:\s*hidden)\b/i.test(style)) return true;
  return false;
}

function isStaticScrollFadeTrap(tag, attrs, sourceLines, lineNo) {
  if (NON_CONTENT_OPACITY_TAGS.has(tag)) return false;
  if (isHiddenFormOrUtilityControl(attrs, sourceLines, lineNo)) return false;
  if (/\btype\s*=\s*["']?(?:file|hidden)["']?/i.test(attrs)) return false;
  const cls = getAttr(attrs, 'class') || getAttr(attrs, 'className');
  if (UTILITY_HIDDEN_CLASS_RE.test(cls)) return false;
  if (UTILITY_HIDDEN_ROLE_RE.test(attrs)) return false;
  const style = getAttr(attrs, 'style');
  if (!/(?:^|;)\s*opacity\s*:\s*0(?:\.0+)?(?:\s*;|\s*$)/i.test(style)) return false;
  if (/(?:^|;)\s*pointer-events\s*:\s*none\b/i.test(style)) return false;
  if (/(?:^|;)\s*(?:left|top)\s*:\s*-\d{3,}px\b/i.test(style)) return false;
  if (/(?:^|;)\s*(?:width|height)\s*:\s*[01](?:px)?\s*(?:;|$)/i.test(style)) return false;
  if (/(?:^|;)\s*clip(?:-path)?\s*:/i.test(style)) return false;
  return true;
}

function auditSwiftStatic(source, filename, opts, p) {
  const gSel = normGrp(opts.check || 'all'), violations = [], srcLines = source.split('\n');
  const lineAt = idx => source.slice(0, idx).split('\n').length;
  const add = (srcKind, grp, code, line, msg) => { if ((gSel === 'all' || gSel === grp) && !hasRuleExemptComment(srcLines, line)) violations.push({ source: srcKind, group: grp, code, file: filename, line, message: msg }); };
  // Strip comments while preserving newlines, then parse SwiftUI brace tree + chained trailing modifiers
  let clean = '', inStr = false, inLn = false, inBlk = 0;
  for (let i = 0; i < source.length; i++) {
    const c = source[i], nx = source[i + 1] || '';
    if (inLn) { if (c === '\n') { inLn = false; clean += '\n'; } else clean += ' '; continue; }
    if (inBlk) { if (c === '/' && nx === '*') { inBlk++; clean += '  '; i++; } else if (c === '*' && nx === '/') { inBlk--; clean += '  '; i++; } else clean += c === '\n' ? '\n' : ' '; continue; }
    if (!inStr && c === '/' && nx === '/') { inLn = true; clean += '  '; i++; continue; }
    if (!inStr && c === '/' && nx === '*') { inBlk = 1; clean += '  '; i++; continue; }
    if (c === '"' && source[i - 1] !== '\\') inStr = !inStr;
    clean += c;
  }
  const root = { start: 0, end: clean.length, line: 1, head: '', tail: '', children: [] }, stack = [root];
  let sStr = false, ln = 1;
  for (let i = 0; i < clean.length; i++) {
    const c = clean[i];
    if (c === '\n') { ln++; continue; }
    if (c === '"' && clean[i - 1] !== '\\') { sStr = !sStr; continue; }
    if (sStr) continue;
    if (c === '{') {
      const node = { start: i, end: clean.length, line: ln, head: clean.slice(clean.lastIndexOf('\n', i) + 1, i).trim(), tail: '', children: [] };
      stack[stack.length - 1].children.push(node); stack.push(node);
    } else if (c === '}' && stack.length > 1) {
      const node = stack.pop(); node.end = i;
      let j = i + 1;
      while (j < clean.length) {
        const wd = clean.slice(j).match(/^\s*\.[A-Za-z_]/);
        if (!wd) break;
        j += wd[0].length - 1;
        let dp = 0, db = 0, qs = false;
        while (j < clean.length) {
          const ch = clean[j];
          if (ch === '"' && clean[j - 1] !== '\\') qs = !qs;
          else if (!qs) {
            if (ch === '(') dp++; else if (ch === ')') { dp = Math.max(0, dp - 1); if (!dp && !db) { j++; break; } }
            else if (ch === '{') db++; else if (ch === '}') { if (!db && !dp) break; db = Math.max(0, db - 1); if (!db && !dp) { j++; break; } }
            else if (ch === '\n' && !dp && !db) break;
          }
          j++;
        }
      }
      node.tail = clean.slice(i + 1, j);
    }
  }
  if (p.anti_slop) {
    const maxPills = opts.maxCardPills ?? 4, maxWords = opts.maxStaticCardWords ?? 110;
    const walk = (n, bAnc, mAnc, cAnc) => {
      const bordered = /\.(?:stroke|strokeBorder)\s*\(/.test(n.tail) || /\.border\s*\(\s*(?!Color\.clear\b)/.test(n.tail);
      const modal = /\.(?:sheet|fullScreenCover|popover)\s*\(/.test(n.tail + ' ' + n.head);
      const confirmModal = /\.(?:sheet|fullScreenCover|popover|alert|confirmationDialog)\s*\(|\b(?:ModalBackdrop|ConfirmModal|ConfirmDialog|ConfirmSheet)\b/i.test(n.head);
      if (bordered && bAnc.length) add('anti-slop', 'nested-borders', 'nested-border-depth', n.line, `nested bordered SwiftUI container depth=${bAnc.length + 1}`);
      if (modal && mAnc.length) add('anti-slop', 'interaction', 'nested-modals', n.line, 'nested SwiftUI modal inside open modal');
      const slice = clean.slice(n.start, n.end);
      if (/\b(?:VStack|HStack|ZStack|GroupBox)\b/.test(n.head) && n.children.length <= 2) {
        const pills = (slice.match(/\.clipShape\s*\(\s*Capsule\s*\(\s*\)\s*\)|Capsule\s*\(\s*\)\s*\.fill/g) || []).length;
        if (pills > maxPills) add('anti-slop', 'density', 'excessive-pills', n.line, `SwiftUI container has ${pills} capsule pills (>${maxPills})`);
      }
      let own = slice.slice(1);
      for (let i = n.children.length - 1; i >= 0; i--) { const ch = n.children[i]; own = own.slice(0, ch.start - n.start - 1) + ' '.repeat(ch.end - ch.start + 1) + own.slice(ch.end - n.start); }
      if (confirmModal || cAnc) for (const bm of own.matchAll(/\bButton\s*\(\s*"(OK|Ok|Confirm|Proceed|Yes|Submit)"/g)) add('anti-slop', 'interaction', 'bare-confirm-label', lineAt(n.start + 1 + bm.index), `bare SwiftUI modal confirm Button("${bm[1]}") without Verb+Target`);
      const texts = [...own.matchAll(/\bText\s*\(\s*"([^"\n]{3,80})"\s*\)/g)];
      for (let i = 1; i < texts.length; i++) if (texts[i][1].trim().toLowerCase() === texts[i - 1][1].trim().toLowerCase() && !/\b(?:if|else|switch|case|ForEach|struct|func)\b/.test(own.slice(texts[i - 1].index + texts[i - 1][0].length, texts[i].index))) add('anti-slop', 'density', 'duplicate-adjacent-content', lineAt(n.start + 1 + texts[i].index), `duplicate adjacent SwiftUI Text("${texts[i][1]}")`);
      for (const ch of n.children) walk(ch, bordered ? [...bAnc, n] : bAnc, modal ? [...mAnc, n] : mAnc, confirmModal || cAnc);
    };
    walk(root, [], [], false);
    for (const m of clean.matchAll(/\bconfirmLabel\s*[:=]\s*"(OK|Ok|Confirm|Proceed|Yes|Submit)"/g)) add('anti-slop', 'interaction', 'bare-confirm-label', lineAt(m.index), `bare SwiftUI confirmLabel "${m[1]}" without Verb+Target`);
    for (const m of clean.matchAll(/\.overlay\s*\(\s*alignment\s*:\s*\.leading\s*\)\s*\{\s*Rectangle\s*\(\s*\)/g)) add('anti-slop', 'nested-borders', 'colored-left-border', lineAt(m.index), 'leading vertical Rectangle left-border accent bar');
    for (const m of clean.matchAll(/\.opacity\s*\(\s*0(?:\.0+)?\s*\)(?:[\s\S]{0,80}?\.animation\s*\()/g)) add('anti-slop', 'layout-geometry', 'scroll-fade-trap', lineAt(m.index), 'static .opacity(0) paired with .animation(...) fade trap');
    for (const m of clean.matchAll(/\bText\s*\(\s*"([^"]{240,})"\s*\)/g)) { const w = m[1].trim().split(/\s+/).filter(Boolean).length; if (w > maxWords) add('anti-slop', 'density', 'card-word-bloat', lineAt(m.index), `SwiftUI Text literal has ${w} words (>${maxWords})`); }
    for (const m of clean.matchAll(/\b(?:Text|Label)\s*\(\s*"((?:[^"\\\n]|\\.)+)"\s*\)/g)) { const lit = m[1].replace(/\\"/g, '"'), bm = lit.match(AI_BUZZWORD_RE); if (RAW_JSON_UI_RE.test(lit)) add('anti-slop', 'density', 'raw-json-in-ui', lineAt(m.index), `raw JSON in SwiftUI (${lit.slice(0, 48)})`); if (bm) add('anti-slop', 'density', 'ai-buzzword-copy', lineAt(m.index), `AI buzzword ("${bm[0]}")`); }
  }
  if (p.max_bg_luminance != null) for (const m of clean.matchAll(/\.preferredColorScheme\s*\(\s*\.light\s*\)/g)) add('style-pack', 'style-pack', 'bg-luminance-cap', lineAt(m.index), 'light color scheme banned by profile');
  if (p.banned_hue_bands?.length) {
    for (const m of clean.matchAll(/(?:0x([0-9a-fA-F]{6})\b|"#([0-9a-fA-F]{6})")/g)) { const rgb = parseHexRgb(m[1] || m[2]), hit = rgb && p.banned_hue_bands.find(b => rgbInBand(rgb, b)); if (hit) add('style-pack', 'style-pack', 'banned-color-hue', lineAt(m.index), `banned ${hit.name || 'hue'} hex (${m[0]})`); }
    if (p.banned_hue_bands.some(b => b?.name === 'yellow')) for (const m of clean.matchAll(/\bColor\.yellow\b/g)) add('style-pack', 'style-pack', 'banned-color-hue', lineAt(m.index), 'Color.yellow banned by profile');
  }
  if (p.ban_middle_dot) for (const m of clean.matchAll(/"([^"\n]*(?:\s·\s|[¶§])[^"\n]*)"/g)) { const l = lineAt(m.index); if (!/contains\(|replacingOccurrences|components\(separatedBy/.test(srcLines[l - 1] || '')) add('style-pack', 'style-pack', 'middle-dot-separator', l, `middle-dot literal (${m[1].slice(0, 32)})`); }
  if (p.ban_gradients) for (const m of clean.matchAll(/\b(?:LinearGradient|RadialGradient|AngularGradient)\s*\(/g)) add('style-pack', 'style-pack', 'decorative-gradient', lineAt(m.index), `SwiftUI ${m[0].slice(0, -1)} banned by profile`);
  if (p.ban_glows) for (const m of clean.matchAll(/\.shadow\s*\(\s*color\s*:\s*(?!Color\.black\b|Color\.clear\b|\.black\b|\.clear\b)[^)]+/g)) add('style-pack', 'style-pack', 'chromatic-glow', lineAt(m.index), `chromatic SwiftUI shadow (${m[0].slice(0, 40)})`);
  if (p.ban_emoji_sparkles) {
    for (const m of clean.matchAll(/systemName\s*:\s*"(?:sparkles|wand\.and\.stars)"/g)) add('style-pack', 'style-pack', 'sparkle-icon', lineAt(m.index), `sparkle SF Symbol (${m[0]})`);
    for (const m of clean.matchAll(/\b(?:Text|Label)\s*\(\s*"([^"\n]+)"/g)) if (EMOJI_RE.test(m[1])) add('style-pack', 'style-pack', 'emoji-icon', lineAt(m.index), `emoji in SwiftUI (${m[1].slice(0, 32)})`);
  }
  return { file: filename, mode: 'static', violations };
}

export function auditStaticSource(source, filename = 'input.html', opts = {}) {
  const p = resolveProfile(opts);
  if (!p.anti_slop && !hasActiveStyleKnobs(p)) return { file: filename, mode: 'static', skipped: true, reason: 'anti-slop disabled', violations: [] };
  if (/\.swift$/i.test(filename)) return auditSwiftStatic(source, filename, opts, p);
  const gSel = normGrp(opts.check || 'all'), violations = [], lineAt = idx => source.slice(0, idx).split('\n').length, sourceLines = source.split('\n');
  const add = (srcKind, grp, code, line, msg) => { if ((gSel === 'all' || gSel === grp) && !hasRuleExemptComment(sourceLines, line)) violations.push({ source: srcKind, group: grp, code, file: filename, line, message: msg }); };

  const cssSegs = /\.css$/i.test(filename) ? [{ text: source, baseOffset: 0 }] : [...source.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/gi)].map(m => ({ text: m[1], baseOffset: m.index + m[0].indexOf('>') + 1 }));
  const borderedClasses = extractBorderedCssClasses(cssSegs.map(s => s.text).join('\n'));
  for (const seg of cssSegs) {
    const css = seg.text.replace(/\/\*[\s\S]*?\*\//g, m => m.replace(/[^\n]/g, ' '));
    if (p.anti_slop) {
      for (const m of css.matchAll(/border-left\s*:\s*([2-9]|\d{2,})px\s+solid\s+([^;}\n]+)/gi)) if (!/^(?:transparent|inherit|currentcolor|var\(--(?:border|hairline|line|divider))/i.test(m[2].trim())) add('anti-slop', 'nested-borders', 'colored-left-border', lineAt(seg.baseOffset + m.index), `thick left-border accent bar (${m[0].trim()})`);
      for (const rm of css.matchAll(/([^{}]+)\{([^{}]+)\}/g)) {
        const sel = rm[1], body = rm[2], ruleLine = lineAt(seg.baseOffset + rm.index + (sel.match(/^\s*/)?.[0].length || 0)), selParts = sel.split(',').map(s => s.trim()).filter(Boolean), bgAlpha = parseCssBgAlpha(body);
        if (/(?:^|;)\s*cursor\s*:\s*pointer\b/i.test(body) && selParts.some(sp => /(?::disabled|\[disabled\b|\[aria-disabled\s*=\s*["']?true["']?\])/i.test(sp.replace(/:not\([^)]*\)/gi, '')))) add('anti-slop', 'interaction', 'disabled-pointer-cursor', ruleLine, `disabled selector sets cursor:pointer (${sel.trim().slice(0, 60)})`);
        if (bgAlpha !== null) {
          if (selParts.some(sp => !/lightbox|\blb\b|::backdrop|ctx|menu/i.test(sp) && /(?:^|[\s>+~])(?:dialog|\.(?:modal|v5-modal|confirm-card|confirm-modal|confirm-dialog)|\[role\s*=\s*["']?(?:alert)?dialog["']?\])(?![a-z0-9_-])/i.test(sp)) && bgAlpha < 0.85) add('anti-slop', 'interaction', 'transparent-modal-backdrop', ruleLine, `modal surface low-alpha background (alpha=${bgAlpha.toFixed(2)})`);
          else if (selParts.some(sp => !/ctx|menu/i.test(sp) && /(?:::backdrop|\.(?:modal-backdrop|v5-backdrop|confirm-scrim|dialog-backdrop))(?![a-z0-9_-])/i.test(sp)) && bgAlpha < 0.15 && !/backdrop-filter\s*:\s*blur/i.test(body)) add('anti-slop', 'interaction', 'transparent-modal-backdrop', ruleLine, `modal scrim transparent (alpha=${bgAlpha.toFixed(2)})`);
        }
      }
    }
    if (p.max_bg_luminance != null) {
      for (const m of css.matchAll(/prefers-color-scheme\s*:\s*light/gi)) add('style-pack', 'style-pack', 'bg-luminance-cap', lineAt(seg.baseOffset + m.index), 'prefers-color-scheme: light banned by profile');
      for (const m of css.matchAll(/(?:^|[}\s])(?:body|html|:root)\s*\{([^}]+)\}/gi)) { const bgM = m[1].match(/background(?:-color)?\s*:\s*(#[0-9a-fA-F]{3,8})\b/i), rgb = bgM && parseHexRgb(bgM[1]); if (rgb && rgbLum(rgb) > p.max_bg_luminance) add('style-pack', 'style-pack', 'bg-luminance-cap', lineAt(seg.baseOffset + m.index), `light root background ${bgM[1]} > ${p.max_bg_luminance}`); }
    }
    if (p.banned_hue_bands?.length) for (const m of css.matchAll(/#[0-9a-fA-F]{3,8}\b/g)) { const rgb = parseHexRgb(m[0]), hit = rgb && p.banned_hue_bands.find(b => rgbInBand(rgb, b)); if (hit) add('style-pack', 'style-pack', 'banned-color-hue', lineAt(seg.baseOffset + m.index), `banned ${hit.name || 'hue'} color ${m[0]}`); }
    if (p.ban_uppercase_eyebrows) for (const m of css.matchAll(/text-transform\s*:\s*uppercase\b/gi)) add('style-pack', 'style-pack', 'uppercase-eyebrow', lineAt(seg.baseOffset + m.index), 'text-transform: uppercase banned by profile');
    if (p.ban_gradients) {
      for (const m of css.matchAll(/repeating-linear-gradient\s*\(/gi)) add('style-pack', 'style-pack', 'grid-background', lineAt(seg.baseOffset + m.index), 'decorative repeating-linear-gradient grid background');
      for (const m of css.matchAll(/(?:^|[;\s{])background(?:-image)?\s*:\s*[^;{}\n]*(?:linear|radial|conic)-gradient\(/gi)) if (!/repeating-linear-gradient/i.test(m[0])) add('style-pack', 'style-pack', 'decorative-gradient', lineAt(seg.baseOffset + m.index), `decorative gradient (${m[0].trim().slice(0, 64)})`);
    }
    if (p.ban_glows) for (const m of css.matchAll(/box-shadow\s*:\s*([^;}\n]+)/gi)) {
      if (/\binset\b/i.test(m[1])) add('style-pack', 'style-pack', 'bezel-chrome', lineAt(seg.baseOffset + m.index), `inset bezel box-shadow`);
      const rgba = m[1].match(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i);
      if (rgba && Math.max(+rgba[1], +rgba[2], +rgba[3]) - Math.min(+rgba[1], +rgba[2], +rgba[3]) >= 25) add('style-pack', 'style-pack', 'chromatic-glow', lineAt(seg.baseOffset + m.index), `chromatic box-shadow glow`);
    }
  }

  if (p.anti_slop && !/\.css$/i.test(filename)) for (const m of source.matchAll(/\bconfirmLabel\s*[:=]\s*["'`](OK|Ok|Confirm|Proceed|Yes|Submit)["'`]/g)) add('anti-slop', 'interaction', 'bare-confirm-label', lineAt(m.index), `bare confirmLabel "${m[1]}" without Verb+Target`);
  if (!/\.css$/i.test(filename) && (!/\.(?:js|mjs|ts)$/i.test(filename) || /<[a-zA-Z][a-zA-Z0-9-]*[\s>]/.test(source))) {
    const isCodeFile = /\.(?:js|mjs|ts)$/i.test(filename);
    const markup = source.replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, m => m.replace(/[^\n]/g, ' ')).replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, m => m.replace(/[^\n]/g, ' ')).replace(/<!--[\s\S]*?-->/g, m => m.replace(/[^\n]/g, ' '));
    const stack = [], maxCardPills = opts.maxCardPills ?? 4;
    for (const m of markup.matchAll(/<(\/?)([a-zA-Z][a-zA-Z0-9-]*)\b([^>]*?)(\/?)>/g)) {
      const isClose = m[1] === '/', tag = m[2].toLowerCase(), attrs = m[3] || '', selfClose = m[4] === '/' || VOID_TAGS.has(tag);
      if (isClose) {
        for (let i = stack.length - 1; i >= 0; i--) if (stack[i].tag === tag) {
          const popped = stack.splice(i)[0], innerSlice = markup.slice(popped.startIdx, m.index);
          if (p.anti_slop && popped.isCard) {
            const textOnly = innerSlice.replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim(), words = textOnly ? textOnly.split(' ').length : 0;
            if (words > (opts.maxStaticCardWords ?? 110)) add('anti-slop', 'density', 'card-word-bloat', popped.line, `<${popped.label}> has ${words} words`);
            if (popped.leafCount > (opts.maxCardElements ?? 18)) add('anti-slop', 'density', 'card-element-bloat', popped.line, `<${popped.label}> has ${popped.leafCount} child elements`);
            if (popped.pillCount > maxCardPills) add('anti-slop', 'density', 'excessive-pills', popped.line, `<${popped.label}> has ${popped.pillCount} pill/badge elements (>${maxCardPills})`);
          }
          if (p.anti_slop && popped.tag === 'button' && !/\$\{/.test(innerSlice)) {
            const bTxt = innerSlice.replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim();
            if ((popped.isConfirmBtn || stack.some(x => x.inConfirmSurface)) && BARE_CONFIRM_RE.test(bTxt)) add('anti-slop', 'interaction', 'bare-confirm-label', popped.line, `bare modal/confirm button "${bTxt}" without Verb+Target`);
            if (!popped.isHidden && !stack.some(x => x.isMenu) && (ROW_DELETE_BTN_RE.test(bTxt) || (/^(?:delete|remove)\b/i.test(popped.aria) && (!bTxt || /^[×✕✖🗑]$/.test(bTxt))))) { const rowAnc = [...stack].reverse().find(x => x.isListRow); if (rowAnc) rowAnc.hasDelBtn = true; }
          }
          if (p.anti_slop && popped.isListRow && popped.hasDelBtn) { const listAnc = [...stack].reverse().find(x => x.isListContainer); if (listAnc) listAnc.delRows++; }
          if (p.anti_slop && popped.isListContainer && popped.delRows >= 3) add('anti-slop', 'density', 'repeated-row-delete', popped.line, `<${popped.label}> shows inline delete buttons on ${popped.delRows} sibling rows (>=3)`);
          break;
        }
        continue;
      }
      const tagLine = lineAt(m.index), cls = getAttr(attrs, 'class') || getAttr(attrs, 'className'), label = tag + (cls ? '.' + cls.trim().split(/\s+/)[0] : ''), styleAttr = getAttr(attrs, 'style'), isHidden = isHiddenFormOrUtilityControl(attrs, sourceLines, tagLine);
      if (p.ban_native_select && tag === 'select' && !isHidden) add('style-pack', 'style-pack', 'raw-select', tagLine, 'native <select> element banned by profile');
      if (p.anti_slop && isStaticScrollFadeTrap(tag, attrs, sourceLines, tagLine)) add('anti-slop', 'layout-geometry', 'scroll-fade-trap', tagLine, `inline opacity:0 content (<${tag}>)`);
      for (const anc of stack) { if (anc.isCard && !CONTAINER_TAGS.has(tag)) anc.leafCount++; if (anc.isCard && PILL_CLASS_RE.test(cls)) anc.pillCount++; }
      const isBordered = (CONTAINER_TAGS.has(tag) || tag === 'span' || tag === 'p') && elementHasInlineFullBorder(attrs, borderedClasses), clsList = cls ? cls.trim().split(/\s+/) : [];
      const isModal = tag === 'dialog' || /\brole\s*=\s*["'](?:alert)?dialog["']/i.test(attrs) || clsList.some(c => /^(?:v5-modal|modal|confirm-(?:card|modal|dialog))$/.test(c));
      const inConfirmSurface = isModal || /\b(?:confirm-acts|modal-actions)\b/i.test(cls) || /\b(?:aria-modal\s*=\s*["']true["']|data-confirm-modal)\b/i.test(attrs), isConfirmBtn = /\b(?:data-confirm|data-act\s*=\s*["']go["'])\b/i.test(attrs) || clsList.includes('confirm-btn');
      if (p.anti_slop && tag === 'input' && /\btype\s*=\s*["']?(?:submit|button)["']?/i.test(attrs) && (isConfirmBtn || stack.some(x => x.inConfirmSurface))) { const val = getAttr(attrs, 'value').trim(); if (val && !/\$\{/.test(val) && BARE_CONFIRM_RE.test(val)) add('anti-slop', 'interaction', 'bare-confirm-label', tagLine, `bare modal/confirm input "${val}" without Verb+Target`); }
      if (p.anti_slop && (tag === 'button' || tag === 'input') && /(?:^|\s)disabled(?:\s*=|\s|$)|\baria-disabled\s*=\s*["']?true["']?/i.test(attrs) && /(?:^|;)\s*cursor\s*:\s*pointer\b/i.test(styleAttr)) add('anti-slop', 'interaction', 'disabled-pointer-cursor', tagLine, `disabled <${tag}> sets inline cursor:pointer`);
      if (p.anti_slop && isModal && !/lightbox|\blb\b/i.test(`${getAttr(attrs, 'id')} ${cls}`)) { const a = parseCssBgAlpha(styleAttr); if (a !== null && a < 0.85) add('anti-slop', 'interaction', 'transparent-modal-backdrop', tagLine, `<${label}> transparent/low-alpha inline background (alpha=${a.toFixed(2)})`); }
      if (p.anti_slop && isBordered) { const bAnc = stack.filter(x => x.isBordered); if (bAnc.length) add('anti-slop', 'nested-borders', 'nested-border-depth', tagLine, `nested bordered container depth=${bAnc.length + 1}: ${[...bAnc.map(x => x.label), label].join(' > ')}`); }
      if (p.anti_slop && isModal && stack.some(x => x.isModal)) add('anti-slop', 'interaction', 'nested-modals', tagLine, `nested modal <${label}> inside open modal`);
      if (!selfClose) stack.push({ tag, label, line: tagLine, startIdx: m.index + m[0].length, isBordered, isModal, inConfirmSurface, isConfirmBtn, isHidden, aria: getAttr(attrs, 'aria-label') || getAttr(attrs, 'title'), isMenu: /\brole\s*=\s*["']menu["']/i.test(attrs) || clsList.includes('ov-pop'), isListContainer: !isCodeFile && (tag === 'ul' || tag === 'ol' || tag === 'tbody' || clsList.some(c => c === 'list' || c === 'rows' || c === 'v5-flat-list')), isListRow: !isCodeFile && (tag === 'li' || tag === 'tr' || clsList.some(c => c === 'row' || c === 'list-row' || c === 'v5-srow')), hasDelBtn: false, delRows: 0, isCard: (tag === 'article' || CARD_CLASS_RE.test(cls)) && !stack.some(x => x.isCard), leafCount: 0, pillCount: 0 });
    }
    if (p.anti_slop) {
      if (!isCodeFile) for (const tm of markup.replace(/<(pre|code)\b[^>]*>[\s\S]*?<\/\1>/gi, m => m.replace(/[^\n]/g, ' ')).matchAll(/>([^<]+)</g)) {
        const txt = tm[1], bm = txt.match(AI_BUZZWORD_RE);
        if (!txt.trim() || /\$\{/.test(txt)) continue;
        if (RAW_JSON_UI_RE.test(txt)) add('anti-slop', 'density', 'raw-json-in-ui', lineAt(tm.index + 1), `raw JSON in UI (${txt.trim().slice(0, 48)})`);
        if (bm) add('anti-slop', 'density', 'ai-buzzword-copy', lineAt(tm.index + 1), `AI buzzword ("${bm[0]}")`);
      }
      let prevH = null;
      for (const m of markup.matchAll(/<(h[1-6])\b[^>]*>([\s\S]*?)<\/\1>/gi)) {
        const txt = m[2].replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim(), norm = txt.toLowerCase();
        if (prevH && norm.length >= 3 && prevH.norm === norm && !markup.slice(prevH.end, m.index).replace(/<[^>]+>/g, '').trim()) add('anti-slop', 'density', 'duplicate-adjacent-content', lineAt(m.index), `duplicate adjacent heading "${txt.slice(0, 40)}"`);
        prevH = { norm, end: m.index + m[0].length };
      }
      const stripTags = s => String(s || '').replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim();
      const staticToks = s => stripTags(s).toLowerCase().replace(/[^a-z0-9\s]+/g, ' ').split(/\s+/).filter(w => w.length >= 3);
      for (const m of markup.matchAll(/<(div|li)\b[^>]*class\s*=\s*["'][^"']*\b(?:row|app-row|list-row)\b[^"']*["'][^>]*>([\s\S]*?)<\/\1>/gi)) {
        const inner = m[2];
        if (/\$\{/.test(inner)) continue;
        const smallM = inner.match(/<small\b[^>]*>([\s\S]*?)<\/small>/i);
        if (!smallM) continue;
        const subTxt = stripTags(smallM[1]), subLow = subTxt.toLowerCase();
        if (subLow.length < 3) continue;
        const pillM = inner.match(/<(?:i|span)\b[^>]*class\s*=\s*["'][^"']*\b(?:pill|badge)\b[^"']*["'][^>]*>([\s\S]*?)<\/(?:i|span)>/i);
        const pillLow = pillM ? stripTags(pillM[1]).toLowerCase() : '';
        if (pillLow.length >= 3 && (subLow === pillLow || subLow.endsWith(` ${pillLow}`) || subLow.includes(`— ${pillLow}`) || subLow.includes(`- ${pillLow}`))) {
          add('anti-slop', 'density', 'redundant-row-subtitle', lineAt(m.index), `row subtitle "${subTxt.slice(0, 40)}" repeats adjacent status badge "${pillLow}"`);
          continue;
        }
        const titleM = inner.match(/<(?:strong|b)\b[^>]*>([\s\S]*?)<\/(?:strong|b)>/i) || inner.match(/<span\b[^>]*>([^<]+)<small\b/i);
        const titleLow = titleM ? stripTags(titleM[1]).toLowerCase() : '';
        if (titleLow.length >= 3) {
          const sT = staticToks(subLow), tSet = new Set(staticToks(titleLow));
          const ov = sT.length && tSet.size ? sT.filter(w => tSet.has(w)).length / sT.length : 0;
          if (subLow === titleLow || (sT.length <= 5 && ov >= 0.75)) {
            add('anti-slop', 'density', 'redundant-row-subtitle', lineAt(m.index), `row subtitle "${subTxt.slice(0, 40)}" repeats row title "${titleLow.slice(0, 40)}"`);
          }
        }
      }
      for (const m of markup.matchAll(/<button\b[^>]*\bdata-option\s*=[^>]*>([\s\S]*?)<\/button>/gi)) {
        const inner = m[1];
        if (/\$\{/.test(inner)) continue;
        const words = stripTags(inner).split(/\s+/).filter(Boolean).length;
        const blocks = (inner.match(/<(?:p|div|small|br)\b/gi) || []).length;
        if (words > 24 || blocks > 2) {
          add('anti-slop', 'density', 'sprawling-decision-options', lineAt(m.index), `decision option button has ${words} words / ${blocks} text blocks (max 24 words, <=2 blocks)`);
        }
      }
    }
    if (p.ban_button_arrows) for (const m of markup.matchAll(/<button\b[^>]*>([\s\S]*?)<\/button>/gi)) { const txt = m[1].replace(/<[^>]+>/g, '').trim(); if (/(?:→|->|➜|➔)\s*$/.test(txt)) add('style-pack', 'style-pack', 'button-arrow', lineAt(m.index), `decorative arrow in <button>: "${txt.slice(0, 32)}"`); }
    if (p.ban_emoji_sparkles) {
      for (const m of markup.matchAll(/\b(?:IconSparkles|wand\.and\.stars)\b|✨/g)) add('style-pack', 'style-pack', 'sparkle-icon', lineAt(m.index), `sparkle/wand icon (${m[0]})`);
      for (const m of markup.matchAll(new RegExp(EMOJI_RE.source, 'gu'))) if (m[0] !== '✨') add('style-pack', 'style-pack', 'emoji-icon', lineAt(m.index), `emoji in UI markup (${m[0]})`);
    }
    if (p.ban_middle_dot) for (const m of markup.matchAll(/[¶§]|\s·\s/g)) add('style-pack', 'style-pack', 'middle-dot-separator', lineAt(m.index), `middle-dot/separator glyph (${JSON.stringify(m[0])})`);
    if (p.ban_curved_charts) for (const m of markup.matchAll(/<svg\b[^>]*class\s*=\s*["'][^"']*\bchart\b[^"']*["'][^>]*>([\s\S]*?)<\/svg>/gi)) if (/<(?:linearGradient|radialGradient)\b/i.test(m[1]) || /\bd\s*=\s*["'][^"']*[CSQ][^"']*["']/i.test(m[1])) add('style-pack', 'style-pack', 'curved-or-gradient-chart', lineAt(m.index), 'curved Bezier or gradient SVG chart');
  }
  return { file: filename, mode: 'static', violations };
}

function walkUiFiles(targetPath) {
  const abs = path.resolve(targetPath);
  if (!fs.existsSync(abs)) return [];
  if (fs.statSync(abs).isFile()) return UI_EXT_RE.test(abs) ? [abs] : [];
  const out = [];
  const walk = d => {
    for (const ent of fs.readdirSync(d, { withFileTypes: true })) {
      if (ent.name === 'node_modules' || ent.name === '.git' || ent.name === 'target' || ent.name === 'dist') continue;
      const p = path.join(d, ent.name);
      if (ent.isDirectory()) walk(p);
      else if (UI_EXT_RE.test(ent.name)) out.push(p);
    }
  };
  walk(abs);
  return out;
}

export function auditStaticFiles(paths, opts = {}) {
  const profile = resolveProfile(opts);
  if (!profile.anti_slop && !hasActiveStyleKnobs(profile)) return { mode: 'static', skipped: true, reason: 'anti-slop disabled', filesChecked: 0, violations: [] };
  const files = [...new Set(paths.flatMap(walkUiFiles))], violations = [];
  for (const f of files) violations.push(...auditStaticSource(fs.readFileSync(f, 'utf8'), f, { ...opts, profile }).violations);
  return { mode: 'static', filesChecked: files.length, violations };
}

export function parseGitDiffAddedLines(diffText) {
  const byFile = new Map();
  let curFile = null;
  let curLine = 0;
  for (const rawLine of String(diffText || '').split('\n')) {
    if (rawLine.startsWith('+++ ')) {
      const p = rawLine.slice(4).trim();
      if (p === '/dev/null') { curFile = null; continue; }
      curFile = p.startsWith('b/') ? p.slice(2) : p;
      if (curFile.startsWith('"') && curFile.endsWith('"')) curFile = curFile.slice(1, -1);
      if (!byFile.has(curFile)) byFile.set(curFile, new Set());
      continue;
    }
    if (rawLine.startsWith('--- ') || rawLine.startsWith('diff --git ')) continue;
    const hunk = rawLine.match(/^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@/);
    if (hunk) {
      curLine = Number(hunk[1]);
      continue;
    }
    if (!curFile || curLine <= 0) continue;
    if (rawLine.startsWith('+')) {
      byFile.get(curFile).add(curLine);
      curLine++;
    } else if (rawLine.startsWith(' ')) {
      curLine++;
    }
  }
  return byFile;
}

function getGitDiffTargets(baseRef, cwd = process.cwd()) {
  let repoRoot = '';
  try {
    repoRoot = execFileSync('git', ['rev-parse', '--show-toplevel'], { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
  } catch {
    return [];
  }
  if (!repoRoot) return [];

  const gitDiff = args => execFileSync('git', ['-c', 'diff.noprefix=false', '-c', 'core.quotepath=false', 'diff', '--unified=0', '--no-color', ...args], {
    cwd: repoRoot,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'ignore'],
    maxBuffer: 20 * 1024 * 1024,
  });

  const addedByRel = new Map();
  const mergeDiff = text => {
    for (const [rel, lines] of parseGitDiffAddedLines(text)) {
      if (!addedByRel.has(rel)) addedByRel.set(rel, new Set());
      const dst = addedByRel.get(rel);
      for (const ln of lines) dst.add(ln);
    }
  };

  if (baseRef) {
    try { mergeDiff(gitDiff([baseRef, '--'])); } catch { return []; }
  } else {
    let usedHead = false;
    try {
      mergeDiff(gitDiff(['HEAD', '--']));
      usedHead = true;
    } catch {}
    if (!usedHead) {
      try { mergeDiff(gitDiff(['--'])); } catch {}
      try { mergeDiff(gitDiff(['--cached', '--'])); } catch {}
    }
    try {
      const untracked = execFileSync('git', ['-c', 'core.quotepath=false', 'ls-files', '--others', '--exclude-standard'], {
        cwd: repoRoot,
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'ignore'],
      }).split('\n').map(s => s.trim()).filter(Boolean);
      for (const rel of untracked) {
        if (UI_EXT_RE.test(rel) && !addedByRel.has(rel)) addedByRel.set(rel, null);
      }
    } catch {}
  }

  const TEST_FILE_RE = /(?:^|[\\/])(?:__tests__[\\/]|[^\\/]+\.(?:test|spec)\.[a-z0-9]+$)/i;
  const targets = [];
  for (const [rel, addedLines] of addedByRel) {
    if (!UI_EXT_RE.test(rel) || TEST_FILE_RE.test(rel)) continue;
    if (addedLines !== null && addedLines.size === 0) continue;
    const abs = path.resolve(repoRoot, rel);
    if (!fs.existsSync(abs) || !fs.statSync(abs).isFile()) continue;
    targets.push({ file: abs, addedLines });
  }
  return targets;
}

export function auditGitDiff(baseRef = '', opts = {}) {
  const profile = resolveProfile(opts);
  if (!profile.anti_slop && !hasActiveStyleKnobs(profile)) return { mode: 'diff', skipped: true, reason: 'anti-slop disabled', filesChecked: 0, violations: [] };
  const targets = getGitDiffTargets(baseRef, opts.cwd || process.cwd());
  if (!targets.length) return { mode: 'diff', filesChecked: 0, violations: [] };
  const violations = [];
  for (const { file, addedLines } of targets) {
    const res = auditStaticSource(fs.readFileSync(file, 'utf8'), file, { ...opts, profile });
    for (const v of res.violations) if (addedLines === null || addedLines.has(v.line)) violations.push(v);
  }
  return { mode: 'diff', filesChecked: targets.length, violations };
}

function parseCliOpts(argv) {
  const argVal = f => { const i = argv.indexOf(f); return i >= 0 ? argv[i + 1] : undefined; }, overrides = {};
  if (argVal('--max-bg-luminance') !== undefined) overrides.max_bg_luminance = Number(argVal('--max-bg-luminance'));
  for (const [f, k] of [['--ban-yellow', 'ban_yellow'], ['--ban-middle-dot', 'ban_middle_dot'], ['--ban-native-select', 'ban_native_select'], ['--ban-uppercase-eyebrows', 'ban_uppercase_eyebrows'], ['--ban-gradients', 'ban_gradients'], ['--ban-glows', 'ban_glows'], ['--ban-emoji-sparkles', 'ban_emoji_sparkles'], ['--ban-curved-charts', 'ban_curved_charts']]) if (argv.includes(f)) overrides[k] = true;
  return { jsonOut: argv.includes('--json'), check: normGrp(argVal('--check') || 'all'), profile: argVal('--profile'), stylePack: argVal('--style-pack'), disableAntiSlop: argv.includes('--disable-anti-slop'), profileOverrides: overrides };
}

async function main() {
  const argv = process.argv.slice(2), cli = parseCliOpts(argv);
  if (cli.check !== 'all' && !CHECK_GROUPS.includes(cli.check)) { console.error(`Unknown --check group "${cli.check}". Expected one of: all, ${CHECK_GROUPS.join(', ')}`); process.exit(2); }
  const domIdx = argv.indexOf('--dom'), staticIdx = argv.indexOf('--static'), diffIdx = argv.indexOf('--diff');
  let result;
  if (domIdx >= 0) { if (!argv[domIdx + 1]) { console.error('--dom requires a file path or URL'); process.exit(2); } result = await auditDeslopUrl(argv[domIdx + 1], cli); }
  else if (staticIdx >= 0) { const targets = []; for (let i = staticIdx + 1; i < argv.length && !argv[i].startsWith('--'); i++) targets.push(argv[i]); if (!targets.length) { console.error('--static requires at least one file or directory'); process.exit(2); } result = auditStaticFiles(targets, cli); }
  else if (diffIdx >= 0) { const next = argv[diffIdx + 1]; result = auditGitDiff(next && !next.startsWith('--') ? next : '', cli); }
  else { console.error('Usage: deslop-verify.mjs [--dom <file|url> | --static <paths...> | --diff [baseRef]] [--check all|nested-borders|density|layout-geometry|interaction|style-pack] [--profile <json>] [--style-pack <name>] [--disable-anti-slop] [--json]'); process.exit(2); }
  if (cli.jsonOut) console.log(JSON.stringify(result, null, 2));
  else if (result.skipped) console.log(`deslop-verify SKIPPED (${result.reason})`);
  else if (result.violations.length) {
    console.error(`deslop-verify FAILED (${result.violations.length} violation(s), check=${cli.check}):`);
    for (const v of result.violations) console.error(`  - [${v.group}/${v.code}] ${v.file ? `${v.file}:${v.line} ` : ''}${v.message}`);
  } else console.log(`deslop-verify PASSED (mode=${result.mode}, check=${cli.check}, files=${result.filesChecked ?? 1}, 0 violations)`);
  process.exit(result.violations.length ? 1 : 0);
}

if (process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url))) {
  await main();
}
