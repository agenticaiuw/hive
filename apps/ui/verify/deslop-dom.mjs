// Headless DOM/CSS geometry and visual-clutter verifier (split from deslop-verify.mjs).
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { findChrome, launchHeadlessBrowser } from './headless-browser.mjs';
import { hasActiveStyleKnobs, normGrp, resolveProfile } from './deslop-profile.mjs';

export function buildDeslopDomExpression(opts = {}) {
  const profile = resolveProfile(opts);
  const cfg = {
    maxCardWords: opts.maxCardWords ?? profile.max_card_words ?? null,
    maxSectionWords: opts.maxSectionWords ?? profile.max_section_words ?? null,
    maxCardElements: opts.maxCardElements ?? profile.max_card_elements ?? null,
    maxCardPills: opts.maxCardPills ?? profile.max_card_pills ?? null,
    maxViewportControls: opts.maxViewportControls ?? profile.max_viewport_controls ?? null,
    maxCardBorderedBoxes: opts.maxCardBorderedBoxes ?? profile.max_card_bordered_boxes ?? null,
    maxRowLines: opts.maxRowLines ?? profile.max_row_lines ?? null,
    badgeRatioThreshold: opts.badgeRatioThreshold ?? profile.routine_badge_ratio_threshold ?? null,
    maxDecisionOptionWords: opts.maxDecisionOptionWords ?? profile.max_decision_option_words ?? (profile.ban_sprawling_decision_options ? 24 : null),
    rowSelectors: Array.isArray(profile.row_selectors) ? profile.row_selectors : [],
    listSelectors: Array.isArray(profile.list_selectors) ? profile.list_selectors : [],
    modalSelectors: Array.isArray(profile.modal_selectors) ? profile.modal_selectors : [],
    viewportWidth: opts.width ?? null,
    profile,
  };
  return `(() => {
    const CFG = ${JSON.stringify(cfg)}, PROF = CFG.profile || {};
    const ROW_SEL = ['.row', '.app-row', '.list-row', 'li', ...(CFG.rowSelectors || [])].join(',');
    const DEL_ROW_SEL = ['li', 'tr', '.row', '.list-row', '.item', '[role=listitem]', '[role=row]', 'div', ...(CFG.rowSelectors || [])].join(',');
    const LIST_SEL = ['ul', 'ol', 'tbody', '.list', '.rows', '[role=list]', 'table', ...(CFG.listSelectors || [])].join(',');
    const MODAL_BASE = ['dialog[open]', '[role=dialog]', '[role=alertdialog]', '[aria-modal="true"]', '.modal', '.confirm-card', '.confirm-modal', '.confirm-dialog', ...(CFG.modalSelectors || [])].join(',');
    const VIS_MODAL_SEL = ['dialog[open]', '[role=dialog]', '.modal', ...(CFG.modalSelectors || [])].join(',');
    const CONF_SCOPE = [MODAL_BASE, '.confirm-acts', '.modal-actions', '[data-confirm-modal]'].join(',');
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
    const borderClutterCards = CFG.maxCardBorderedBoxes == null ? [] : els.filter(el => el.matches('article,section,dialog,[role=dialog],.card,.panel,[data-card],.approval-card,.modal') && el !== document.body)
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
      const limit = c.matches('section,main') ? CFG.maxSectionWords : CFG.maxCardWords;
      if (limit != null) { const words = visWords(c); if (words > limit) denseCards.push({ el: tagCls(c), words, limit }); }
      if (CFG.maxCardElements != null) {
        const leafEls = [...c.querySelectorAll('*')].filter(e => visOpaque(e) && !e.closest('svg') && (e.matches('button,a,input,select,textarea,img,svg') || [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()))).length;
        if (leafEls > CFG.maxCardElements) crowdedCards.push({ el: tagCls(c), elements: leafEls, limit: CFG.maxCardElements });
      }
      if (CFG.maxCardPills != null) {
        const pillCount = [...c.querySelectorAll('.badge,.pill,.tag,.chip,[data-badge],span')].filter(isPillLike).length;
        if (pillCount > CFG.maxCardPills) excessivePillContainers.push({ el: tagCls(c), pills: pillCount, limit: CFG.maxCardPills });
      }
    }
    const viewportControls = els.filter(el => el.matches('button,a[href],input:not([type=hidden]),select,textarea,[role=button],[role=tab]') && (() => { const r = el.getBoundingClientRect(); return r.top < innerHeight && r.bottom > 0 && r.left < innerWidth && r.right > 0; })()).length;
    const multiLabelInputs = [];
    for (const grp of els.filter(el => el.matches('.field,.form-field,.form-group,.input-group,fieldset,label') || (el.tagName === 'DIV' && el.querySelector(':scope > input:not([type=hidden]):not([type=checkbox]):not([type=radio]), :scope > select, :scope > textarea')))) {
      const inputs = [...grp.querySelectorAll(':scope > input:not([type=hidden]):not([type=checkbox]):not([type=radio]), :scope > select, :scope > textarea')].filter(visOpaque);
      if (inputs.length !== 1) continue;
      const lbls = [...grp.children].filter(ch => ch !== inputs[0] && visOpaque(ch) && !ch.matches('button,svg,input,select,textarea,.error,.field-error,[data-error]') && ch.getAttribute('role') !== 'alert' && (ch.innerText || '').trim().length > 0);
      if (lbls.length > 1) multiLabelInputs.push({ el: tagCls(grp), labels: lbls.length });
    }
    const rowClutter = CFG.maxRowLines == null ? [] : els.filter(el => el.matches('li,.row,.list-row,.rail-task,.agent,.session')).map(row => {
      const lines = new Set([...row.querySelectorAll('div,p,small,span,h3,h4,strong')].filter(e => visOpaque(e) && [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())).map(e => Math.round(e.getBoundingClientRect().top / 6))).size;
      return lines > CFG.maxRowLines ? { el: tagCls(row), lines } : null;
    }).filter(Boolean);
    const routineBadgeLists = [];
    if (CFG.badgeRatioThreshold != null) for (const lg of els.filter(el => el.matches('ul,ol,tbody,.list,.rows,[role=list]'))) {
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
    if (PROF.ban_redundant_filler_subtitles) for (const row of els.filter(el => el.matches(ROW_SEL))) {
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
    if (CFG.maxDecisionOptionWords != null) for (const opt of els.filter(el => el.matches('.decision-options button,.inline-decision [data-option],.sr-opt'))) {
      const words = normTxt(opt.innerText).split(/\\s+/).filter(Boolean).length;
      const r = opt.getBoundingClientRect();
      const lines = new Set([...opt.querySelectorAll('div,p,small,span,strong,b')].filter(e => visOpaque(e) && [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())).map(e => Math.round(e.getBoundingClientRect().top / 8))).size;
      if (words > CFG.maxDecisionOptionWords || r.height > 88 || lines > 2) sprawlingDecisionOptions.push({ el: tagCls(opt), words, height: Math.round(r.height), lines });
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
    const visibleModals = els.filter(el => el.matches(VIS_MODAL_SEL)).length, stackedToasts = els.filter(el => el.matches('.toast,[role=status].toast,[data-toast]')).length, nonClickableRows = [];
    for (const row of els.filter(el => el.matches('li,.row,.list-row'))) {
      if (row.matches('a,button') || getComputedStyle(row).cursor === 'pointer' || row.hasAttribute('onclick')) continue;
      const acts = [...row.querySelectorAll('a,button')].filter(visOpaque);
      if (acts.length === 1 && row.getBoundingClientRect().width > 180 && acts[0].getBoundingClientRect().width / row.getBoundingClientRect().width < 0.3) nonClickableRows.push(tagCls(row));
    }
    const isDomExempt = el => { if (!el) return false; if (el.closest?.('[data-rule-exempt]')) return true; for (let s = el.previousSibling; s; s = s.previousSibling) { if (s.nodeType === 8 && /@rule-exempt\\b/i.test(s.nodeValue || '')) return true; if (s.nodeType === 1 || (s.nodeType === 3 && s.textContent.trim())) break; } return false; };
    const BARE_CONF_DOM_RE = /^(?:ok|confirm|proceed|yes|submit)$/i, ROW_DEL_DOM_RE = /^(?:[×✕✖]|delete|remove)$/i;
    const bareConfirmLabels = !PROF.ban_bare_confirm_buttons ? [] : els.filter(el => !isDomExempt(el) && el.matches('button,[role=button],input[type=submit],input[type=button]') && (el.closest(CONF_SCOPE) || el.matches('[data-confirm],[data-act="go"],.confirm-btn'))).map(btn => ({ el: tagCls(btn), label: (btn.tagName === 'INPUT' ? (btn.value || '') : (btn.innerText || btn.textContent || '')).replace(/\\s+/g, ' ').trim() })).filter(x => BARE_CONF_DOM_RE.test(x.label));
    const repeatedRowDeletes = [];
    if (PROF.ban_row_inline_delete_x) for (const lg of els.filter(el => !isDomExempt(el) && el.matches(LIST_SEL) && !(el.tagName === 'TABLE' && el.querySelector('tbody')))) {
      const rows = [...lg.children].filter(ch => visOpaque(ch) && ch.matches(DEL_ROW_SEL));
      const delRows = rows.length >= 3 ? rows.filter(r => !isDomExempt(r) && [...r.querySelectorAll('button,[role=button]')].some(b => { if (!visOpaque(b) || b.closest('[role=menu],.ov-pop')) return false; const txt = (b.innerText || b.textContent || '').replace(/\\s+/g, ' ').trim(), aria = (b.getAttribute('aria-label') || b.getAttribute('title') || '').trim(); return ROW_DEL_DOM_RE.test(txt) || (/^(?:delete|remove)\\b/i.test(aria) && (!txt || /^[×✕✖🗑]$/.test(txt))); })).length : 0;
      if (delRows >= 3) repeatedRowDeletes.push({ el: tagCls(lg), count: delRows, total: rows.length });
    }
    const elIdCls = el => (el.id || '') + ' ' + (typeof el.className === 'string' ? el.className : ''), transparentModals = [];
    for (const el of els.filter(el => !isDomExempt(el) && el.matches(MODAL_BASE) && !/lightbox|\\blb\\b/i.test(elIdCls(el)))) {
      const s = getComputedStyle(el), bg = parseRgb(s.backgroundColor), alpha = bg ? bg[3] : 0;
      if (alpha < 0.85 && (!s.backgroundImage || s.backgroundImage === 'none')) {
        const r = el.getBoundingClientRect(), hasOpaqueChild = r.width >= innerWidth * 0.9 && r.height >= innerHeight * 0.9 && [...el.children].some(ch => { if (!visOpaque(ch)) return false; const cb = parseRgb(getComputedStyle(ch).backgroundColor); return cb && cb[3] >= 0.85; });
        if (!hasOpaqueChild) transparentModals.push({ el: tagCls(el), alpha: +alpha.toFixed(2), reason: 'surface' });
        else if (alpha < 0.15 && (!s.backdropFilter || s.backdropFilter === 'none')) transparentModals.push({ el: tagCls(el), alpha: +alpha.toFixed(2), reason: 'scrim' });
      }
    }
    for (const el of els.filter(el => !isDomExempt(el) && el.matches('.backdrop,.modal-backdrop,.confirm-scrim,.dialog-backdrop,.scrim,[data-backdrop],[data-scrim]') && !/ctx|context-?menu|menu-scrim|popover-scrim/i.test(elIdCls(el)))) {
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
  const gSel = normGrp(group), p = resolveProfile({ ...opts, profile: opts.profile ?? m?.cfg?.profile }), cfg = m?.cfg || {}, v = [];
  const add = (source, grp, code, msg) => { if (gSel === 'all' || gSel === grp) v.push({ source, group: grp, code, message: msg }); };
  if (p.anti_slop) {
    if (m.nestedBorders?.length) add('anti-slop', 'nested-borders', 'nested-border-depth', `${m.nestedBorders.length} nested bordered container(s): ${m.nestedBorders.slice(0, 4).map(x => `depth=${x.depth} [${x.chain}]`).join('; ')}`);
    if (m.cornerMismatches?.length) add('anti-slop', 'nested-borders', 'concentric-corners', `non-concentric nested radii: ${m.cornerMismatches.map(x => `${x.parent}>${x.child}`).join('; ')}`);
    if (m.multiLabelInputs?.length) add('anti-slop', 'density', 'input-multi-label', `multi-label inputs: ${m.multiLabelInputs.map(x => x.el).join(', ')}`);
    if (m.duplicateAdjacent?.length) add('anti-slop', 'density', 'duplicate-adjacent-content', `duplicate adjacent headings/metrics: ${m.duplicateAdjacent.slice(0, 4).map(x => `"${x.text}"`).join(', ')}`);
    if (m.rawJsonInUi?.length) add('anti-slop', 'density', 'raw-json-in-ui', `raw JSON object rendered outside <pre>/<code>: ${m.rawJsonInUi.slice(0, 4).join(', ')}`);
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
    if (m.transparentModals?.length) add('anti-slop', 'interaction', 'transparent-modal-backdrop', `transparent/low-alpha modal surface or scrim: ${m.transparentModals.slice(0, 4).map(x => `${x.el}(${x.reason},a=${x.alpha})`).join(', ')}`);
    if (m.disabledPointerCursors?.length) add('anti-slop', 'interaction', 'disabled-pointer-cursor', `disabled control using cursor:pointer: ${m.disabledPointerCursors.slice(0, 4).join(', ')}`);
    if (m.mobileKeyboardHints?.length) add('anti-slop', 'interaction', 'mobile-keyboard-hint', `desktop keyboard shortcut hint visible on mobile viewport (<=768px): ${m.mobileKeyboardHints.slice(0, 4).join(', ')}`);
  }
  if (cfg.maxCardBorderedBoxes != null && m.borderClutterCards?.length) add('style-pack', 'style-pack', 'border-clutter-density', `excessive bordered boxes: ${m.borderClutterCards.map(x => `${x.el}(${x.borderedBoxes})`).join(', ')}`);
  if (p.ban_left_accent_bars && m.coloredLeftBorders?.length) add('style-pack', 'style-pack', 'colored-left-border', `left-border accent bar(s): ${m.coloredLeftBorders.join(', ')}`);
  if ((cfg.maxCardWords != null || cfg.maxSectionWords != null) && m.denseCards?.length) add('style-pack', 'style-pack', 'card-word-bloat', `word budget exceeded: ${m.denseCards.map(x => `${x.el}(${x.words}w>${x.limit}w)`).join(', ')}`);
  if (cfg.maxCardElements != null && m.crowdedCards?.length) add('style-pack', 'style-pack', 'card-element-bloat', `element count exceeded: ${m.crowdedCards.map(x => `${x.el}(${x.elements}>${x.limit})`).join(', ')}`);
  if (cfg.maxCardPills != null && m.excessivePillContainers?.length) add('style-pack', 'style-pack', 'excessive-pills', `excessive pills: ${m.excessivePillContainers.map(x => `${x.el}(${x.pills}>${x.limit})`).join(', ')}`);
  if (cfg.maxViewportControls != null && m.viewportControls > cfg.maxViewportControls) add('style-pack', 'style-pack', 'viewport-control-bloat', `${m.viewportControls} interactive controls above fold`);
  if (cfg.maxRowLines != null && m.rowClutter?.length) add('style-pack', 'style-pack', 'row-line-clutter', `list row lines exceeded: ${m.rowClutter.map(x => `${x.el}(${x.lines})`).join(', ')}`);
  if (cfg.badgeRatioThreshold != null && m.routineBadgeLists?.length) add('style-pack', 'style-pack', 'routine-badge-ratio', `badges on >=${Math.round(cfg.badgeRatioThreshold * 100)}% of rows: ${m.routineBadgeLists.map(x => `${x.el}(${x.badgedRows}/${x.totalRows})`).join(', ')}`);
  if (p.ban_redundant_filler_subtitles && m.redundantRowSubtitles?.length) add('style-pack', 'style-pack', 'redundant-row-subtitle', `redundant row subtitle(s): ${m.redundantRowSubtitles.slice(0, 4).map(x => `${x.el}(${x.reason}:"${x.text}")`).join(', ')}`);
  if (cfg.maxDecisionOptionWords != null && m.sprawlingDecisionOptions?.length) add('style-pack', 'style-pack', 'sprawling-decision-options', `sprawling multi-line decision option(s): ${m.sprawlingDecisionOptions.slice(0, 4).map(x => `${x.el}(${x.words}w,${x.height}px,${x.lines}L)`).join(', ')}`);
  if (p.ban_row_inline_delete_x && m.repeatedRowDeletes?.length) add('style-pack', 'style-pack', 'repeated-row-delete', `repeated inline row delete buttons (>=3 rows): ${m.repeatedRowDeletes.slice(0, 4).map(x => `${x.el}(${x.count}/${x.total})`).join(', ')}`);
  if (p.ban_ai_buzzwords && m.aiBuzzwordCopy?.length) add('style-pack', 'style-pack', 'ai-buzzword-copy', `AI-slop marketing buzzword in UI copy: ${m.aiBuzzwordCopy.slice(0, 4).join(', ')}`);
  if (p.ban_bare_confirm_buttons && m.bareConfirmLabels?.length) add('style-pack', 'style-pack', 'bare-confirm-label', `bare confirm button label without Verb+Target: ${m.bareConfirmLabels.slice(0, 4).map(x => `${x.el}("${x.label}")`).join(', ')}`);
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

