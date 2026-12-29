#!/usr/bin/env node
// Deterministic zero-dependency UI deslop verifier (DOM/CSS geometry + fast static structural checks).
// Structural checks only (zero hardcoded English phrase lists):
//   nested-borders  — concentric bordered wrappers (depth >= 2), border clutter, colored left borders, concentric corner radii
//   density         — card/panel word & element budgets, row line budget, multi-label inputs, routine-state badge ratio
//   ornamentation   — gradients/glows, grid backgrounds, pulsing dots, emoji/sparkle icons, eyebrows, unusual glyphs, button arrows, >1 primary CTA, font-size budget, mono nav, curved charts
//   layout-geometry — ragged left alignment, numeric column tabular-nums/right-align, active-tab weight shift, opacity:0 fade traps, inner scrollbars, overflow
//   interaction     — nested modals, non-clickable list rows with tiny trailing links, stacked toasts, raw <select>
// Usage:
//   node product-design/verify/deslop-verify.mjs --dom <file-or-url> [--check all|nested-borders|density|ornamentation|layout-geometry|interaction] [--json]
//   node product-design/verify/deslop-verify.mjs --static <path...> [--check ...] [--json]
//   node product-design/verify/deslop-verify.mjs --diff [baseRef] [--check ...] [--json]
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { findChrome, launchHeadlessBrowser } from './headless-browser.mjs';

export const CHECK_GROUPS = ['nested-borders', 'density', 'ornamentation', 'layout-geometry', 'interaction'];
const UI_EXT_RE = /\.(?:html|htm|css|svelte|jsx|tsx|vue)$/i;
const VOID_TAGS = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr']);
const CONTAINER_TAGS = new Set(['div', 'section', 'article', 'aside', 'main', 'nav', 'header', 'footer', 'ul', 'ol', 'li', 'dl', 'details', 'figure', 'fieldset', 'form', 'blockquote', 'dialog', 'table']);
const CARD_CLASS_RE = /\b(?:card|panel|box|tile|sheet|modal|dialog|row|list-row|item-card|approval-card|summary-card)\b/i;

export function buildDeslopDomExpression(opts = {}) {
  const cfg = {
    maxCardWords: opts.maxCardWords ?? 90,
    maxSectionWords: opts.maxSectionWords ?? 140,
    maxCardElements: opts.maxCardElements ?? 18,
    maxViewportControls: opts.maxViewportControls ?? 45,
    maxCardBorderedBoxes: opts.maxCardBorderedBoxes ?? 5,
    maxFontSizes: opts.maxFontSizes ?? 5,
    maxRowLines: opts.maxRowLines ?? 3,
    badgeRatioThreshold: opts.badgeRatioThreshold ?? 0.5,
  };
  return `(() => {
    const CFG = ${JSON.stringify(cfg)};
    const parseRgb = c => {
      const m = String(c || '').match(/rgba?\\(\\s*(\\d+),\\s*(\\d+),\\s*(\\d+)(?:,\\s*([\\d.]+))?\\s*\\)/);
      return m ? [+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]] : null;
    };
    const isChromatic = c => !!c && c[3] >= 0.05 && (Math.max(c[0], c[1], c[2]) - Math.min(c[0], c[1], c[2])) >= 25;
    const vis = el => {
      if (!el || el.nodeType !== 1) return false;
      if (el.checkVisibility && !el.checkVisibility({ checkOpacity: false, checkVisibilityCSS: true })) return false;
      const s = getComputedStyle(el);
      if (s.display === 'none' || s.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    };
    const visOpaque = el => vis(el) && parseFloat(getComputedStyle(el).opacity) > 0.01;
    const tagCls = el => el.tagName.toLowerCase() + (el.id ? '#' + el.id : '') + (typeof el.className === 'string' && el.className.trim() ? '.' + el.className.trim().split(/\\s+/).slice(0, 2).join('.') : '');
    const isVisibleBorderSide = (w, st, col) => {
      if ((parseFloat(w) || 0) < 0.5 || !st || st === 'none' || st === 'hidden') return false;
      const c = parseRgb(col);
      return !c || c[3] >= 0.04;
    };
    const hasBoxShadowBorder = s => {
      if (!s.boxShadow || s.boxShadow === 'none') return false;
      for (const seg of s.boxShadow.split(/,(?![^(]*\\))/)) {
        const nums = seg.replace(/rgba?\\([^)]*\\)/g, '').match(/-?[\\d.]+px/g) || [];
        const spread = nums.length >= 4 ? parseFloat(nums[3]) : 0;
        const blur = nums.length >= 3 ? parseFloat(nums[2]) : 0;
        const col = parseRgb(seg);
        if (spread >= 0.5 && blur <= 1 && (!col || col[3] >= 0.05)) return true;
      }
      return false;
    };
    const CONTROL_SEL = 'input,textarea,select,button,a,code,pre,kbd,hr,svg,img,video,canvas,td,th';
    const isBorderedBox = el => {
      if (!visOpaque(el) || el.matches(CONTROL_SEL) || el === document.body || el === document.documentElement) return false;
      const s = getComputedStyle(el);
      const sides = [
        isVisibleBorderSide(s.borderTopWidth, s.borderTopStyle, s.borderTopColor),
        isVisibleBorderSide(s.borderRightWidth, s.borderRightStyle, s.borderRightColor),
        isVisibleBorderSide(s.borderBottomWidth, s.borderBottomStyle, s.borderBottomColor),
        isVisibleBorderSide(s.borderLeftWidth, s.borderLeftStyle, s.borderLeftColor),
      ].filter(Boolean).length;
      return sides >= 3 || hasBoxShadowBorder(s);
    };
    const isBorderedBadgeOrPill = el => {
      if (!visOpaque(el) || el.matches('button,input,textarea,select,a,code,pre,kbd')) return false;
      const r = el.getBoundingClientRect();
      if (r.height > 40 || r.width > 240) return false;
      const s = getComputedStyle(el);
      const sides = [
        isVisibleBorderSide(s.borderTopWidth, s.borderTopStyle, s.borderTopColor),
        isVisibleBorderSide(s.borderRightWidth, s.borderRightStyle, s.borderRightColor),
        isVisibleBorderSide(s.borderBottomWidth, s.borderBottomStyle, s.borderBottomColor),
        isVisibleBorderSide(s.borderLeftWidth, s.borderLeftStyle, s.borderLeftColor),
      ].filter(Boolean).length;
      return sides >= 3;
    };

    const allVis = [...document.querySelectorAll('*')].filter(vis);
    const els = allVis.filter(visOpaque);

    // 1. nested-borders: concentric bordered containers, border clutter density, colored left borders, concentric nested corners
    const borderedEls = els.filter(el => isBorderedBox(el) || isBorderedBadgeOrPill(el));
    const borderedSet = new Set(borderedEls);
    const nestedBorders = [];
    for (const el of borderedEls) {
      const chain = [tagCls(el)];
      let depth = 0;
      for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
        if (borderedSet.has(p)) { depth++; chain.unshift(tagCls(p)); }
      }
      if (depth >= 1) nestedBorders.push({ depth: depth + 1, chain: chain.join(' > ') });
    }
    const borderClutterCards = [];
    const cardContainers = els.filter(el => el.matches('article,section,dialog,[role=dialog],.card,.panel,[data-card],.approval-card,.modal') && el !== document.body);
    for (const c of cardContainers) {
      const innerBoxes = borderedEls.filter(b => b !== c && c.contains(b)).length;
      if (innerBoxes > CFG.maxCardBorderedBoxes) borderClutterCards.push({ el: tagCls(c), borderedBoxes: innerBoxes });
    }
    const coloredLeftBorders = [];
    const cornerMismatches = [];
    for (const el of els) {
      const s = getComputedStyle(el);
      const blw = parseFloat(s.borderLeftWidth) || 0, btw = parseFloat(s.borderTopWidth) || 0;
      if (blw >= 2 && blw > btw && s.borderLeftStyle !== 'none' && isChromatic(parseRgb(s.borderLeftColor))) {
        coloredLeftBorders.push(tagCls(el));
      }
      const outerR = parseFloat(s.borderTopLeftRadius) || 0;
      const padL = parseFloat(s.paddingLeft) || 0, padT = parseFloat(s.paddingTop) || 0;
      const pad = Math.min(padL, padT);
      if (outerR >= 8 && pad >= 4 && el.children.length > 0 && el.children.length <= 8) {
        const pr = el.getBoundingClientRect();
        for (const ch of [...el.children].filter(visOpaque)) {
          const cs = getComputedStyle(ch);
          const innerR = parseFloat(cs.borderTopLeftRadius) || 0;
          if (innerR < 2) continue;
          const cr = ch.getBoundingClientRect();
          const flushCorner = Math.abs(cr.left - (pr.left + padL)) <= 3 && (Math.abs(cr.top - (pr.top + padT)) <= 3 || Math.abs((pr.bottom - parseFloat(s.paddingBottom)) - cr.bottom) <= 3);
          const expected = Math.max(0, outerR - pad);
          if (flushCorner && Math.abs(innerR - expected) > 4) {
            cornerMismatches.push({ parent: tagCls(el), child: tagCls(ch), outerR: Math.round(outerR), pad: Math.round(pad), innerR: Math.round(innerR), expected: Math.round(expected) });
          }
        }
      }
    }

    // 2. density: word bloat, element count per card, viewport control bloat, row line count, multi-label inputs, routine-state badge ratio
    const visibleWords = root => {
      let txt = '';
      const tw = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let n; (n = tw.nextNode()); ) {
        const p = n.parentElement;
        if (p && visOpaque(p) && !p.closest('pre,code,script,style')) txt += ' ' + n.textContent;
      }
      return txt.trim().split(/\\s+/).filter(Boolean).length;
    };
    const denseCards = [];
    const crowdedCards = [];
    const checkedCards = els.filter(el => el.matches('article,.card,.panel,[data-card],.approval-card,dialog,[role=dialog],.popover,.tooltip,header,.banner') && el !== document.body);
    for (const c of checkedCards) {
      if (checkedCards.some(other => other !== c && c.contains(other))) continue;
      const words = visibleWords(c);
      const limit = c.matches('section,main') ? CFG.maxSectionWords : CFG.maxCardWords;
      if (words > limit) denseCards.push({ el: tagCls(c), words, limit });
      const leafEls = [...c.querySelectorAll('*')].filter(e => {
        if (!visOpaque(e) || e.closest('svg')) return false;
        if (e.matches('button,a,input,select,textarea,img,svg')) return true;
        return [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim());
      }).length;
      if (leafEls > CFG.maxCardElements) crowdedCards.push({ el: tagCls(c), elements: leafEls, limit: CFG.maxCardElements });
    }
    const viewportControls = els.filter(el => {
      if (!el.matches('button,a[href],input:not([type=hidden]),select,textarea,[role=button],[role=tab]')) return false;
      const r = el.getBoundingClientRect();
      return r.top < window.innerHeight && r.bottom > 0 && r.left < window.innerWidth && r.right > 0;
    }).length;
    const multiLabelInputs = [];
    for (const grp of els.filter(el => el.matches('.field,.form-field,.form-group,.input-group,fieldset,label') || (el.tagName === 'DIV' && el.querySelector(':scope > input:not([type=hidden]):not([type=checkbox]):not([type=radio]), :scope > select, :scope > textarea')))) {
      const inputs = [...grp.querySelectorAll(':scope > input:not([type=hidden]):not([type=checkbox]):not([type=radio]), :scope > select, :scope > textarea')].filter(visOpaque);
      if (inputs.length !== 1) continue;
      const nonErrorTexts = [...grp.children].filter(ch => {
        if (ch === inputs[0] || !visOpaque(ch) || ch.matches('button,svg,input,select,textarea')) return false;
        if (ch.getAttribute('role') === 'alert' || ch.matches('.error,.field-error,[data-error]')) return false;
        return (ch.innerText || '').trim().length > 0;
      });
      if (nonErrorTexts.length > 1) multiLabelInputs.push({ el: tagCls(grp), labels: nonErrorTexts.length });
    }
    const rowClutter = [];
    for (const row of els.filter(el => el.matches('li,.row,.list-row,.rail-task,.agent,.session'))) {
      const textEls = [...row.querySelectorAll('div,p,small,span,h3,h4,strong')].filter(e => visOpaque(e) && [...e.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()));
      const lines = new Set(textEls.map(e => Math.round(e.getBoundingClientRect().top / 6))).size;
      if (lines > CFG.maxRowLines) rowClutter.push({ el: tagCls(row), lines });
    }
    const routineBadgeLists = [];
    const listGroups = els.filter(el => el.matches('ul,ol,tbody,.list,.rows,[role=list]'));
    for (const lg of listGroups) {
      const rows = [...lg.children].filter(visOpaque);
      if (rows.length < 3) continue;
      let badged = 0;
      for (const r of rows) {
        const hasBadge = [...r.querySelectorAll('.badge,.pill,.tag,.chip,[data-badge],span')].some(sp => {
          if (!visOpaque(sp) || sp.matches('button,a,input')) return false;
          if (sp.matches('.badge,.pill,.tag,.chip,[data-badge]')) return true;
          const st = getComputedStyle(sp);
          const bg = parseRgb(st.backgroundColor);
          const rad = parseFloat(st.borderTopLeftRadius) || 0;
          const rc = sp.getBoundingClientRect();
          return rad >= 6 && rc.height <= 30 && rc.width <= 160 && ((bg && bg[3] >= 0.08) || isBorderedBadgeOrPill(sp));
        });
        if (hasBadge) badged++;
      }
      if (badged / rows.length >= CFG.badgeRatioThreshold) {
        routineBadgeLists.push({ el: tagCls(lg), badgedRows: badged, totalRows: rows.length });
      }
    }

    // 3. ornamentation: gradients, glows, grid backgrounds, pulsing dots, emoji/sparkle icons, eyebrows, unusual glyphs, button arrows, multiple primary CTAs, font sizes, mono nav, curved charts
    const EMOJI_RE = /[\\u{1F300}-\\u{1FAFF}\\u2728\\u2B50\\u26A1\\u2705\\u274C\\u274E\\u26A0\\u2764\\uFE0F]/u;
    const decorativeGradients = [], chromaticGlows = [], gridBackgrounds = [], pulsingDots = [];
    const emojiIcons = [], sparkleIcons = [], uppercaseEyebrows = [], unusualGlyphs = [], buttonArrows = [];
    const zeroPaddedMarkers = [], fontSizeSet = new Set(), primaryButtons = [], monoControls = [], svgChartViolations = [];
    const tw = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n; (n = tw.nextNode()); ) {
      const p = n.parentElement;
      if (!p || !visOpaque(p) || p.closest('pre,code,script,style')) continue;
      const t = n.textContent || '';
      if (EMOJI_RE.test(t)) emojiIcons.push(tagCls(p) + ':' + t.trim().slice(0, 32));
      if (/[¶§]/.test(t) || /\\s[·|]\\s/.test(t)) unusualGlyphs.push(tagCls(p) + ':' + t.trim().slice(0, 32));
    }
    for (const el of els) {
      const s = getComputedStyle(el);
      const bgImg = s.backgroundImage || '';
      if ((el.tagName !== 'INPUT' || el.type !== 'range') && /(?:repeating-)?(?:linear|radial|conic)-gradient\\(/i.test(bgImg)) {
        const isGrid = /repeating-linear-gradient/i.test(bgImg) || ((bgImg.match(/linear-gradient\\(/gi) || []).length >= 2 && /\\d+px\\s+\\d+px/.test(s.backgroundSize || ''));
        if (isGrid) gridBackgrounds.push(tagCls(el));
        else decorativeGradients.push(tagCls(el));
      }
      if (el.tagName === 'SVG' && el.querySelector('pattern line, pattern path, pattern rect')) {
        const r = el.getBoundingClientRect();
        if (r.width >= 200 && r.height >= 120) gridBackgrounds.push(tagCls(el));
      }
      if (s.boxShadow && s.boxShadow !== 'none' && !el.matches(':focus,:focus-visible,:focus-within')) {
        for (const m of s.boxShadow.matchAll(/rgba?\\(\\s*(\\d+),\\s*(\\d+),\\s*(\\d+)(?:,\\s*([\\d.]+))?\\s*\\)/g)) {
          if (isChromatic([+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]])) { chromaticGlows.push(tagCls(el)); break; }
        }
      }
      const cls = typeof el.className === 'string' ? el.className : '';
      if (el.classList.contains('fx-pulse') || /\\b(?:dot|status|live|indicator)\\b/i.test(cls)) {
        const anims = [s.animationName, getComputedStyle(el, '::before').animationName, getComputedStyle(el, '::after').animationName];
        if (el.classList.contains('fx-pulse') || anims.some(a => a && a !== 'none' && /pulse/i.test(a))) pulsingDots.push(tagCls(el));
      }
      if (/sparkle|wand\\.and\\.stars/i.test(cls + ' ' + (el.getAttribute('data-icon') || '') + ' ' + (el.getAttribute('aria-label') || ''))) {
        sparkleIcons.push(tagCls(el));
      }
      if (s.textTransform === 'uppercase' && !el.matches('kbd,.kbd')) {
        const hasDirect = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim());
        const txt = (el.innerText || '').trim();
        if (hasDirect && txt.length > 3 && txt.length <= 48) uppercaseEyebrows.push(tagCls(el) + ':' + txt.slice(0, 28));
      }
      if (el.matches('span,div,small,h2,h3,h4') && !el.closest('ol,table,time,code,pre')) {
        const direct = [...el.childNodes].filter(n => n.nodeType === 3).map(n => n.textContent).join('').trim();
        if (/^0[1-9]$/.test(direct)) zeroPaddedMarkers.push(tagCls(el) + ':' + direct);
      }
      if (el.tagName === 'BUTTON' && /(?:→|->|➜|➔)\\s*$/.test((el.innerText || '').trim())) {
        buttonArrows.push(tagCls(el) + ':' + (el.innerText || '').trim().slice(0, 28));
      }
      if (el.matches('button,a.btn,a.button,[role=button]') && !el.closest('nav,header')) {
        const bg = parseRgb(s.backgroundColor), fg = parseRgb(s.color);
        const explicitPrimary = el.matches('.primary,.btn-primary,[data-primary],button[type=submit]');
        const highContrastFill = bg && fg && bg[3] >= 0.85 && (Math.abs(bg[0] - fg[0]) + Math.abs(bg[1] - fg[1]) + Math.abs(bg[2] - fg[2]) > 350) && isChromatic(bg);
        if (explicitPrimary || highContrastFill) primaryButtons.push(tagCls(el));
      }
      if (!el.closest('pre,code,kbd,svg')) {
        const hasTxt = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()) || el.matches('input:not([type=hidden]):not([type=checkbox]):not([type=radio]),textarea');
        if (hasTxt) fontSizeSet.add(Math.round(parseFloat(s.fontSize) * 2) / 2);
      }
      if (el.matches('nav button,nav a,[role=tab],[role=menuitem],.tab,.menu-item') && /mono|courier|menlo|consolas/i.test(s.fontFamily)) {
        monoControls.push(tagCls(el));
      }
      if (el.matches('svg.chart,[data-chart] svg,svg[data-chart]') && (el.querySelector('linearGradient,radialGradient') || [...el.querySelectorAll('path')].some(p => /[CSQ]/i.test(p.getAttribute('d') || '')))) {
        svgChartViolations.push(tagCls(el));
      }
    }
    const fontSizes = [...fontSizeSet].sort((a, b) => a - b);

    // 4. layout-geometry: ragged left alignment, numeric column alignment/tabular-nums, weight shift on selection, opacity:0 scroll fade traps, unstyled scrollbars, overflow
    const overflow = Math.max(0, document.documentElement.scrollWidth - window.innerWidth);
    const raggedAlignments = [];
    for (const form of els.filter(el => el.matches('form,.form-stack,[data-stack]'))) {
      const items = [...form.querySelectorAll(':scope > label,:scope > input:not([type=hidden]),:scope > textarea,:scope > select,:scope > button,:scope > .field,:scope > .form-field,:scope > div')].filter(visOpaque);
      if (items.length < 3) continue;
      const lefts = items.map(e => Math.round(e.getBoundingClientRect().left));
      const baseLeft = lefts.slice().sort((a, b) => a - b)[Math.floor(lefts.length / 2)];
      const off = items.filter((e, i) => { const d = Math.abs(lefts[i] - baseLeft); return d >= 2 && d <= 14; });
      if (off.length) raggedAlignments.push({ form: tagCls(form), misaligned: off.map(e => tagCls(e) + '@' + Math.round(e.getBoundingClientRect().left)) });
    }
    const NUM_RE = /^[$€£¥+\\-]?\\s*\\d[\\d,.]*(?:\\s*(?:%|USD|EUR|GBP|kWh))?$/;
    const unalignedNumbers = [];
    for (const tbl of els.filter(el => el.matches('table,.num-list,[data-numeric-list]'))) {
      const cells = [...tbl.querySelectorAll('td,.num,[data-num]')].filter(el => visOpaque(el) && NUM_RE.test((el.innerText || '').trim()));
      if (cells.length < 2) continue;
      const bad = cells.filter(c => {
        const s = getComputedStyle(c);
        const alignedRight = s.textAlign === 'right' || s.textAlign === 'end' || s.justifyContent === 'flex-end';
        const tabular = (s.fontVariantNumeric || '').includes('tabular-nums');
        return !alignedRight || !tabular;
      });
      if (bad.length) unalignedNumbers.push({ container: tagCls(tbl), count: bad.length });
    }
    const weightShifts = [];
    for (const nav of els.filter(el => el.matches('nav,.tabs,[role=tablist],.nav'))) {
      const kids = [...nav.querySelectorAll('button,a,[role=tab]')].filter(visOpaque);
      const on = kids.filter(k => k.classList.contains('active') || k.classList.contains('on') || k.getAttribute('aria-selected') === 'true' || k.getAttribute('aria-pressed') === 'true');
      const off = kids.filter(k => !on.includes(k));
      if (on.length && off.length && Math.abs(Math.round(parseFloat(getComputedStyle(on[0]).fontWeight)) - Math.round(parseFloat(getComputedStyle(off[0]).fontWeight))) > 1) {
        weightShifts.push(tagCls(nav));
      }
    }
    const fadeTraps = allVis.filter(el => {
      if (el.matches('script,style,meta,link,input,select,textarea,option,[hidden],[aria-hidden="true"],.sr-only,.visually-hidden,.tooltip,[role=tooltip],.popover,[role=menu]')) return false;
      const s = getComputedStyle(el);
      if (s.pointerEvents === 'none') return false;
      const r = el.getBoundingClientRect();
      return r.width >= 40 && r.height >= 16 && parseFloat(s.opacity) === 0 && (el.innerText || '').trim().length > 0 && /opacity/i.test(s.transitionProperty || s.transition || '');
    }).map(tagCls);
    const unstyledScrollbars = els.filter(el => {
      if (el === document.body || el === document.documentElement || el.matches('textarea,pre,code')) return false;
      const s = getComputedStyle(el);
      const scrolls = /(?:auto|scroll)/.test(s.overflowY) && el.scrollHeight > el.clientHeight + 8;
      return scrolls && s.scrollbarWidth === 'auto';
    }).map(tagCls);

    // 5. interaction: nested modals, non-clickable list rows with tiny trailing links, stacked toasts, raw <select>
    const visibleModals = els.filter(el => el.matches('dialog,[role=dialog],.modal')).length;
    const rawSelects = els.filter(el => el.tagName === 'SELECT').length;
    const stackedToasts = els.filter(el => el.matches('.toast,[role=status].toast,[data-toast]')).length;
    const nonClickableRows = [];
    for (const row of els.filter(el => el.matches('li,.row,.list-row'))) {
      if (row.matches('a,button') || getComputedStyle(row).cursor === 'pointer' || row.hasAttribute('onclick')) continue;
      const acts = [...row.querySelectorAll('a,button')].filter(visOpaque);
      if (acts.length === 1) {
        const rr = row.getBoundingClientRect(), ar = acts[0].getBoundingClientRect();
        if (rr.width > 180 && ar.width / rr.width < 0.3) nonClickableRows.push(tagCls(row));
      }
    }

    return {
      nestedBorders, borderClutterCards, coloredLeftBorders, cornerMismatches,
      denseCards, crowdedCards, viewportControls, multiLabelInputs, rowClutter, routineBadgeLists,
      decorativeGradients, chromaticGlows, gridBackgrounds, pulsingDots, emojiIcons, sparkleIcons,
      uppercaseEyebrows, unusualGlyphs, zeroPaddedMarkers, buttonArrows, primaryButtons, fontSizes, monoControls, svgChartViolations,
      overflow, raggedAlignments, unalignedNumbers, weightShifts, fadeTraps, unstyledScrollbars,
      nestedModals: visibleModals > 1, visibleModals, rawSelects, stackedToasts, nonClickableRows,
      cfg: CFG,
    };
  })()`;
}

export function collectDomViolations(m, group = 'all') {
  const want = g => group === 'all' || group === g;
  const v = [];
  const add = (grp, code, msg) => { if (want(grp)) v.push({ group: grp, code, message: msg }); };

  if (m.nestedBorders?.length) add('nested-borders', 'nested-border-depth', `${m.nestedBorders.length} nested bordered container(s) (depth >= 2): ${m.nestedBorders.slice(0, 4).map(x => `depth=${x.depth} [${x.chain}]`).join('; ')}`);
  if (m.borderClutterCards?.length) add('nested-borders', 'border-clutter-density', `excessive bordered boxes inside card(s): ${m.borderClutterCards.map(x => `${x.el}(${x.borderedBoxes} boxes)`).join(', ')}`);
  if (m.coloredLeftBorders?.length) add('nested-borders', 'colored-left-border', `colored thick left-accent border(s): ${m.coloredLeftBorders.join(', ')}`);
  if (m.cornerMismatches?.length) add('nested-borders', 'concentric-corners', `non-concentric nested corner radii: ${m.cornerMismatches.map(x => `${x.parent}(r=${x.outerR},pad=${x.pad})>${x.child}(r=${x.innerR},expected~${x.expected})`).join('; ')}`);

  if (m.denseCards?.length) add('density', 'card-word-bloat', `card/panel text exceeds word budget: ${m.denseCards.map(x => `${x.el}(${x.words}w>${x.limit}w)`).join(', ')}`);
  if (m.crowdedCards?.length) add('density', 'card-element-bloat', `card/panel element count exceeds budget: ${m.crowdedCards.map(x => `${x.el}(${x.elements}>${x.limit})`).join(', ')}`);
  if (m.viewportControls > (m.cfg?.maxViewportControls ?? 45)) add('density', 'viewport-control-bloat', `${m.viewportControls} interactive controls above fold (>${m.cfg?.maxViewportControls ?? 45})`);
  if (m.multiLabelInputs?.length) add('density', 'input-multi-label', `input group(s) with >1 non-error label/sublabel: ${m.multiLabelInputs.map(x => `${x.el}(${x.labels})`).join(', ')}`);
  if (m.rowClutter?.length) add('density', 'row-line-clutter', `list row(s) exceed ${m.cfg?.maxRowLines ?? 3} visual text lines: ${m.rowClutter.map(x => `${x.el}(${x.lines} lines)`).join(', ')}`);
  if (m.routineBadgeLists?.length) add('density', 'routine-badge-ratio', `badges on >=50% of sibling rows (badges are for exceptions): ${m.routineBadgeLists.map(x => `${x.el}(${x.badgedRows}/${x.totalRows})`).join(', ')}`);

  if (m.decorativeGradients?.length) add('ornamentation', 'decorative-gradient', `decorative gradient(s): ${m.decorativeGradients.join(', ')}`);
  if (m.chromaticGlows?.length) add('ornamentation', 'chromatic-glow', `chromatic box-shadow glow(s): ${m.chromaticGlows.join(', ')}`);
  if (m.gridBackgrounds?.length) add('ornamentation', 'grid-background', `decorative grid background(s): ${m.gridBackgrounds.join(', ')}`);
  if (m.pulsingDots?.length) add('ornamentation', 'pulsing-dot', `pulsing status dot(s): ${m.pulsingDots.join(', ')}`);
  if (m.emojiIcons?.length) add('ornamentation', 'emoji-icon', `emoji used in UI chrome: ${m.emojiIcons.slice(0, 4).join(', ')}`);
  if (m.sparkleIcons?.length) add('ornamentation', 'sparkle-icon', `sparkle/wand icon(s): ${m.sparkleIcons.join(', ')}`);
  if (m.uppercaseEyebrows?.length) add('ornamentation', 'uppercase-eyebrow', `uppercase eyebrow label(s): ${m.uppercaseEyebrows.slice(0, 4).join(', ')}`);
  if (m.unusualGlyphs?.length) add('ornamentation', 'unusual-glyph-or-separator', `decorative glyph/separator (¶/§/·/|): ${m.unusualGlyphs.slice(0, 4).join(', ')}`);
  if (m.zeroPaddedMarkers?.length) add('ornamentation', 'zero-padded-marker', `zero-padded 01/02 marker(s) outside ordered steps: ${m.zeroPaddedMarkers.join(', ')}`);
  if (m.buttonArrows?.length) add('ornamentation', 'button-arrow', `decorative arrow inside button label(s): ${m.buttonArrows.join(', ')}`);
  if ((m.primaryButtons?.length || 0) > 1) add('ornamentation', 'multiple-primary-buttons', `${m.primaryButtons.length} filled primary buttons in one view (max 1): ${m.primaryButtons.join(', ')}`);
  if ((m.fontSizes?.length || 0) > (m.cfg?.maxFontSizes ?? 5)) add('ornamentation', 'font-size-budget', `${m.fontSizes.length} distinct font sizes (${m.fontSizes.join(', ')}px > ${m.cfg?.maxFontSizes ?? 5})`);
  if (m.monoControls?.length) add('ornamentation', 'mono-nav-control', `monospace font on UI navigation/menu control(s): ${m.monoControls.join(', ')}`);
  if (m.svgChartViolations?.length) add('ornamentation', 'curved-or-gradient-chart', `SVG chart with Bezier curve or gradient fill: ${m.svgChartViolations.join(', ')}`);

  if (m.overflow > 1) add('layout-geometry', 'horizontal-overflow', `horizontal viewport overflow ${m.overflow}px`);
  if (m.raggedAlignments?.length) add('layout-geometry', 'ragged-alignment', `ragged left-edge alignment: ${m.raggedAlignments.map(x => `${x.form}[${x.misaligned.join(',')}]`).join('; ')}`);
  if (m.unalignedNumbers?.length) add('layout-geometry', 'unaligned-numbers', `numeric column(s) missing right-align or tabular-nums: ${m.unalignedNumbers.map(x => `${x.container}(${x.count})`).join(', ')}`);
  if (m.weightShifts?.length) add('layout-geometry', 'weight-shift-selection', `font-weight shift on active tab/nav: ${m.weightShifts.join(', ')}`);
  if (m.fadeTraps?.length) add('layout-geometry', 'scroll-fade-trap', `in-viewport content hidden at opacity:0 with fade transition: ${m.fadeTraps.join(', ')}`);
  if (m.unstyledScrollbars?.length) add('layout-geometry', 'unstyled-scrollbar', `inner scrollable container(s) with default OS scrollbar: ${m.unstyledScrollbars.join(', ')}`);

  if (m.nestedModals) add('interaction', 'nested-modals', `${m.visibleModals} modal dialogs open simultaneously (max 1)`);
  if (m.rawSelects > 0) add('interaction', 'raw-select', `${m.rawSelects} unstyled native <select> element(s)`);
  if (m.stackedToasts >= 2) add('interaction', 'stacked-toasts', `${m.stackedToasts} simultaneous toast notifications stacked`);
  if (m.nonClickableRows?.length) add('interaction', 'non-clickable-row', `non-clickable list row(s) with tiny trailing action link: ${m.nonClickableRows.slice(0, 4).join(', ')}`);
  return v;
}

export async function auditDeslopUrl(target, opts = {}) {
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
    let seq = 1; const pend = new Map();
    ws.addEventListener('message', ev => {
      const m = JSON.parse(ev.data);
      if (m.id && pend.has(m.id)) { const p = pend.get(m.id); pend.delete(m.id); m.error ? p.reject(new Error(m.error.message)) : p.resolve(m.result); }
    });
    const cdp = (method, params = {}) => new Promise((resolve, reject) => { const id = seq++; pend.set(id, { resolve, reject }); ws.send(JSON.stringify({ id, method, params })); });
    await cdp('Page.enable'); await cdp('Runtime.enable');
    await cdp('Emulation.setDeviceMetricsOverride', { width: opts.width || 1280, height: opts.height || 800, deviceScaleFactor: 2, mobile: Boolean(opts.mobile) });
    await cdp('Page.navigate', { url });
    await new Promise(r => setTimeout(r, opts.waitMs ?? 250));
    const metrics = (await cdp('Runtime.evaluate', { returnByValue: true, expression: buildDeslopDomExpression(opts) })).result?.value;
    const violations = collectDomViolations(metrics, opts.check || 'all');
    return { target, mode: 'dom', metrics, violations };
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

export function auditStaticSource(source, filename = 'input.html', opts = {}) {
  const group = opts.check || 'all';
  const want = g => group === 'all' || group === g;
  const violations = [];
  const add = (grp, code, line, msg) => { if (want(grp)) violations.push({ group: grp, code, file: filename, line, message: msg }); };
  const lineAt = idx => source.slice(0, idx).split('\n').length;
  const sourceLines = source.split('\n');

  const cssSegments = /\.css$/i.test(filename)
    ? [{ text: source, baseOffset: 0 }]
    : [...source.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/gi)].map(m => ({
        text: m[1],
        baseOffset: m.index + m[0].indexOf('>') + 1,
      }));
  const borderedClasses = extractBorderedCssClasses(cssSegments.map(s => s.text).join('\n'));

  // CSS-level structural checks (colored left borders, decorative gradients/grids)
  for (const seg of cssSegments) {
    const cssClean = seg.text.replace(/\/\*[\s\S]*?\*\//g, m => m.replace(/[^\n]/g, ' '));
    for (const m of cssClean.matchAll(/border-left\s*:\s*([2-9]|\d{2,})px\s+solid\s+([^;}\n]+)/gi)) {
      const col = m[2].trim();
      if (!/^(?:transparent|inherit|currentcolor|var\(--(?:border|hairline|line|divider))/i.test(col)) {
        add('nested-borders', 'colored-left-border', lineAt(seg.baseOffset + m.index), `thick border-left stripe (${m[0].trim()})`);
      }
    }
    for (const m of cssClean.matchAll(/repeating-linear-gradient\s*\(/gi)) {
      add('ornamentation', 'grid-background', lineAt(seg.baseOffset + m.index), 'decorative repeating-linear-gradient grid background');
    }
    for (const m of cssClean.matchAll(/(?:^|[;\s{])background(?:-image)?\s*:\s*[^;{}\n]*(?:linear|radial|conic)-gradient\(/gi)) {
      if (!/repeating-linear-gradient/i.test(m[0])) {
        add('ornamentation', 'decorative-gradient', lineAt(seg.baseOffset + m.index), `decorative CSS gradient (${m[0].trim().slice(0, 64)})`);
      }
    }
  }

  // Markup-level structural checks (skip pure .css files)
  if (!/\.css$/i.test(filename)) {
    const markup = source
      .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, m => m.replace(/[^\n]/g, ' '))
      .replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, m => m.replace(/[^\n]/g, ' '))
      .replace(/<!--[\s\S]*?-->/g, m => m.replace(/[^\n]/g, ' '));

    // Nested borders & nested modals & card element/word density via tag stack
    const stack = [];
    const tagRe = /<(\/?)([a-zA-Z][a-zA-Z0-9-]*)\b([^>]*?)(\/?)>/g;
    for (const m of markup.matchAll(tagRe)) {
      const isClose = m[1] === '/', tag = m[2].toLowerCase(), attrs = m[3] || '', selfClose = m[4] === '/' || VOID_TAGS.has(tag);
      if (isClose) {
        for (let i = stack.length - 1; i >= 0; i--) {
          if (stack[i].tag === tag) {
            const popped = stack.splice(i)[0];
            if (popped.isCard) {
              const inner = markup.slice(popped.startIdx, m.index);
              const textOnly = inner.replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim();
              const words = textOnly ? textOnly.split(' ').length : 0;
              if (words > (opts.maxStaticCardWords ?? 110)) {
                add('density', 'card-word-bloat', popped.line, `<${popped.label}> has ${words} words (>${opts.maxStaticCardWords ?? 110})`);
              }
              if (popped.leafCount > (opts.maxCardElements ?? 18)) {
                add('density', 'card-element-bloat', popped.line, `<${popped.label}> has ${popped.leafCount} child elements (>${opts.maxCardElements ?? 18})`);
              }
            }
            break;
          }
        }
        continue;
      }
      const tagLine = lineAt(m.index);
      if (tag === 'select' && !isHiddenFormOrUtilityControl(attrs, sourceLines, tagLine)) {
        add('interaction', 'raw-select', tagLine, 'raw native <select> element');
      }
      if (isStaticScrollFadeTrap(tag, attrs, sourceLines, tagLine)) {
        add('layout-geometry', 'scroll-fade-trap', tagLine, `inline opacity:0 content element (<${tag}>)`);
      }
      for (const anc of stack) if (anc.isCard && !CONTAINER_TAGS.has(tag)) anc.leafCount++;

      const isBordered = (CONTAINER_TAGS.has(tag) || tag === 'span' || tag === 'p') && elementHasInlineFullBorder(attrs, borderedClasses);
      const isModal = tag === 'dialog' || /\brole\s*=\s*["']dialog["']/i.test(attrs);
      const clsM = attrs.match(/\bclass(?:Name)?\s*=\s*(?:"([^"]*)"|'([^']*)')/i);
      const cls = clsM ? (clsM[1] || clsM[2] || '') : '';
      const label = tag + (cls ? '.' + cls.trim().split(/\s+/)[0] : '');

      if (isBordered) {
        const borderedAncestors = stack.filter(x => x.isBordered);
        if (borderedAncestors.length >= 1) {
          const chain = [...borderedAncestors.map(x => x.label), label].join(' > ');
          add('nested-borders', 'nested-border-depth', tagLine, `nested bordered container depth=${borderedAncestors.length + 1}: ${chain}`);
        }
      }
      if (isModal && stack.some(x => x.isModal)) {
        add('interaction', 'nested-modals', tagLine, `nested modal <${label}> inside open modal`);
      }
      if (!selfClose) {
        const isCard = (tag === 'article' || CARD_CLASS_RE.test(cls)) && !stack.some(x => x.isCard);
        stack.push({ tag, label, line: tagLine, startIdx: m.index + m[0].length, isBordered, isModal, isCard, leafCount: 0 });
      }
    }

    for (const m of markup.matchAll(/<button\b[^>]*>([\s\S]*?)<\/button>/gi)) {
      const txt = m[1].replace(/<[^>]+>/g, '').trim();
      if (/(?:→|->|➜|➔)\s*$/.test(txt)) add('ornamentation', 'button-arrow', lineAt(m.index), `decorative arrow in <button>: "${txt.slice(0, 32)}"`);
    }
    for (const m of markup.matchAll(/\b(?:IconSparkles|wand\.and\.stars)\b|✨/g)) {
      add('ornamentation', 'sparkle-icon', lineAt(m.index), `sparkle/wand icon (${m[0]})`);
    }
    for (const m of markup.matchAll(/[¶§]|\s·\s/g)) {
      add('ornamentation', 'unusual-glyph-or-separator', lineAt(m.index), `decorative glyph/separator (${JSON.stringify(m[0])})`);
    }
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
  const files = [...new Set(paths.flatMap(walkUiFiles))];
  const violations = [];
  for (const f of files) {
    const res = auditStaticSource(fs.readFileSync(f, 'utf8'), f, opts);
    violations.push(...res.violations);
  }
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

  const targets = [];
  for (const [rel, addedLines] of addedByRel) {
    if (!UI_EXT_RE.test(rel)) continue;
    if (addedLines !== null && addedLines.size === 0) continue;
    const abs = path.resolve(repoRoot, rel);
    if (!fs.existsSync(abs) || !fs.statSync(abs).isFile()) continue;
    targets.push({ file: abs, addedLines });
  }
  return targets;
}

export function auditGitDiff(baseRef = '', opts = {}) {
  const targets = getGitDiffTargets(baseRef, opts.cwd || process.cwd());
  if (!targets.length) return { mode: 'diff', filesChecked: 0, violations: [] };
  const violations = [];
  for (const { file, addedLines } of targets) {
    const res = auditStaticSource(fs.readFileSync(file, 'utf8'), file, opts);
    for (const v of res.violations) {
      if (addedLines === null || addedLines.has(v.line)) violations.push(v);
    }
  }
  return { mode: 'diff', filesChecked: targets.length, violations };
}

async function main() {
  const argv = process.argv.slice(2);
  const jsonOut = argv.includes('--json');
  const checkIdx = argv.indexOf('--check');
  const check = checkIdx >= 0 ? (argv[checkIdx + 1] || 'all') : 'all';
  if (check !== 'all' && !CHECK_GROUPS.includes(check)) {
    console.error(`Unknown --check group "${check}". Expected one of: all, ${CHECK_GROUPS.join(', ')}`);
    process.exit(2);
  }
  const domIdx = argv.indexOf('--dom');
  const staticIdx = argv.indexOf('--static');
  const diffIdx = argv.indexOf('--diff');
  let result;
  if (domIdx >= 0) {
    const target = argv[domIdx + 1];
    if (!target) { console.error('--dom requires a file path or URL'); process.exit(2); }
    result = await auditDeslopUrl(target, { check });
  } else if (staticIdx >= 0) {
    const targets = [];
    for (let i = staticIdx + 1; i < argv.length && !argv[i].startsWith('--'); i++) targets.push(argv[i]);
    if (!targets.length) { console.error('--static requires at least one file or directory'); process.exit(2); }
    result = auditStaticFiles(targets, { check });
  } else if (diffIdx >= 0) {
    const next = argv[diffIdx + 1];
    const baseRef = next && !next.startsWith('--') ? next : '';
    result = auditGitDiff(baseRef, { check });
  } else {
    console.error('Usage: deslop-verify.mjs [--dom <file|url> | --static <paths...> | --diff [baseRef]] [--check all|nested-borders|density|ornamentation|layout-geometry|interaction] [--json]');
    process.exit(2);
  }
  if (jsonOut) console.log(JSON.stringify(result, null, 2));
  else if (result.violations.length) {
    console.error(`deslop-verify FAILED (${result.violations.length} violation(s), check=${check}):`);
    for (const v of result.violations) {
      const loc = v.file ? `${v.file}:${v.line} ` : '';
      console.error(`  - [${v.group}/${v.code}] ${loc}${v.message}`);
    }
  } else {
    console.log(`deslop-verify PASSED (mode=${result.mode}, check=${check}, files=${result.filesChecked ?? 1}, 0 violations)`);
  }
  process.exit(result.violations.length ? 1 : 0);
}

if (process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url))) {
  await main();
}
