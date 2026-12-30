// Static HTML/CSS/JS/Svelte/Swift anti-slop & style-pack verifier (split from deslop-verify.mjs).
import fs from 'node:fs';
import path from 'node:path';
import {
  AI_BUZZWORD_RE, BARE_CONFIRM_RE, CARD_CLASS_RE, CONTAINER_TAGS, EMOJI_RE,
  PILL_CLASS_RE, RAW_JSON_UI_RE, ROW_DELETE_BTN_RE, UI_EXT_RE, VOID_TAGS,
  hasActiveStyleKnobs, normGrp, parseCssBgAlpha, parseHexRgb, resolveProfile, rgbInBand, rgbLum,
} from './deslop-profile.mjs';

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

const extraClassSet = sels => new Set((Array.isArray(sels) ? sels : []).map(s => String(s || '').trim()).filter(Boolean).map(s => s.replace(/^\./, '')).filter(s => /^[A-Za-z_][A-Za-z0-9_-]*$/.test(s)));
const escRe = s => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

function auditSwiftStatic(source, filename, opts, p) {
  const gSel = normGrp(opts.check || 'all'), violations = [], srcLines = source.split('\n');
  const lineAt = idx => source.slice(0, idx).split('\n').length;
  const add = (srcKind, grp, code, line, msg) => { if ((gSel === 'all' || gSel === grp) && !hasRuleExemptComment(srcLines, line)) violations.push({ source: srcKind, group: grp, code, file: filename, line, message: msg }); };
  const maxPills = opts.maxCardPills ?? p.max_card_pills ?? null, maxWords = opts.maxStaticCardWords ?? p.max_static_card_words ?? null;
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
  const walk = (n, bAnc, mAnc, cAnc) => {
    const bordered = /\.(?:stroke|strokeBorder)\s*\(/.test(n.tail) || /\.border\s*\(\s*(?!Color\.clear\b)/.test(n.tail);
    const modal = /\.(?:sheet|fullScreenCover|popover)\s*\(/.test(n.tail + ' ' + n.head);
    const confirmModal = /\.(?:sheet|fullScreenCover|popover|alert|confirmationDialog)\s*\(|\b(?:ModalBackdrop|ConfirmModal|ConfirmDialog|ConfirmSheet)\b/i.test(n.head);
    if (p.anti_slop && bordered && bAnc.length) add('anti-slop', 'nested-borders', 'nested-border-depth', n.line, `nested bordered SwiftUI container depth=${bAnc.length + 1}`);
    if (p.anti_slop && modal && mAnc.length) add('anti-slop', 'interaction', 'nested-modals', n.line, 'nested SwiftUI modal inside open modal');
    const slice = clean.slice(n.start, n.end);
    if (maxPills != null && /\b(?:VStack|HStack|ZStack|GroupBox)\b/.test(n.head) && n.children.length <= 2) {
      const pills = (slice.match(/\.clipShape\s*\(\s*Capsule\s*\(\s*\)\s*\)|Capsule\s*\(\s*\)\s*\.fill/g) || []).length;
      if (pills > maxPills) add('style-pack', 'style-pack', 'excessive-pills', n.line, `SwiftUI container has ${pills} capsule pills (>${maxPills})`);
    }
    let own = slice.slice(1);
    for (let i = n.children.length - 1; i >= 0; i--) { const ch = n.children[i]; own = own.slice(0, ch.start - n.start - 1) + ' '.repeat(ch.end - ch.start + 1) + own.slice(ch.end - n.start); }
    if (p.ban_bare_confirm_buttons && (confirmModal || cAnc)) for (const bm of own.matchAll(/\bButton\s*\(\s*"(OK|Ok|Confirm|Proceed|Yes|Submit)"/g)) add('style-pack', 'style-pack', 'bare-confirm-label', lineAt(n.start + 1 + bm.index), `bare SwiftUI modal confirm Button("${bm[1]}") without Verb+Target`);
    if (p.anti_slop) {
      const texts = [...own.matchAll(/\bText\s*\(\s*"([^"\n]{3,80})"\s*\)/g)];
      for (let i = 1; i < texts.length; i++) if (texts[i][1].trim().toLowerCase() === texts[i - 1][1].trim().toLowerCase() && !/\b(?:if|else|switch|case|ForEach|struct|func)\b/.test(own.slice(texts[i - 1].index + texts[i - 1][0].length, texts[i].index))) add('anti-slop', 'density', 'duplicate-adjacent-content', lineAt(n.start + 1 + texts[i].index), `duplicate adjacent SwiftUI Text("${texts[i][1]}")`);
    }
    for (const ch of n.children) walk(ch, bordered ? [...bAnc, n] : bAnc, modal ? [...mAnc, n] : mAnc, confirmModal || cAnc);
  };
  walk(root, [], [], false);
  if (p.anti_slop) {
    for (const m of clean.matchAll(/\.opacity\s*\(\s*0(?:\.0+)?\s*\)(?:[\s\S]{0,80}?\.animation\s*\()/g)) add('anti-slop', 'layout-geometry', 'scroll-fade-trap', lineAt(m.index), 'static .opacity(0) paired with .animation(...) fade trap');
    for (const m of clean.matchAll(/\b(?:Text|Label)\s*\(\s*"((?:[^"\\\n]|\\.)+)"\s*\)/g)) { const lit = m[1].replace(/\\"/g, '"'); if (RAW_JSON_UI_RE.test(lit)) add('anti-slop', 'density', 'raw-json-in-ui', lineAt(m.index), `raw JSON in SwiftUI (${lit.slice(0, 48)})`); }
  }
  if (p.ban_bare_confirm_buttons) for (const m of clean.matchAll(/\bconfirmLabel\s*[:=]\s*"(OK|Ok|Confirm|Proceed|Yes|Submit)"/g)) add('style-pack', 'style-pack', 'bare-confirm-label', lineAt(m.index), `bare SwiftUI confirmLabel "${m[1]}" without Verb+Target`);
  if (p.ban_left_accent_bars) for (const m of clean.matchAll(/\.overlay\s*\(\s*alignment\s*:\s*\.leading\s*\)\s*\{\s*Rectangle\s*\(\s*\)/g)) add('style-pack', 'style-pack', 'colored-left-border', lineAt(m.index), 'leading vertical Rectangle left-border accent bar');
  if (maxWords != null) for (const m of clean.matchAll(/\bText\s*\(\s*"([^"]{240,})"\s*\)/g)) { const w = m[1].trim().split(/\s+/).filter(Boolean).length; if (w > maxWords) add('style-pack', 'style-pack', 'card-word-bloat', lineAt(m.index), `SwiftUI Text literal has ${w} words (>${maxWords})`); }
  if (p.ban_ai_buzzwords) for (const m of clean.matchAll(/\b(?:Text|Label)\s*\(\s*"((?:[^"\\\n]|\\.)+)"\s*\)/g)) { const bm = m[1].replace(/\\"/g, '"').match(AI_BUZZWORD_RE); if (bm) add('style-pack', 'style-pack', 'ai-buzzword-copy', lineAt(m.index), `AI buzzword ("${bm[0]}")`); }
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

  const extraRows = extraClassSet(p.row_selectors), extraLists = extraClassSet(p.list_selectors), extraModals = extraClassSet(p.modal_selectors);
  const modalClsNames = ['modal', 'confirm-card', 'confirm-modal', 'confirm-dialog', ...extraModals];
  const modalClsAlt = modalClsNames.map(escRe).join('|');
  const modalCssRe = new RegExp(`(?:^|[\\s>+~])(?:dialog|\\.(?:${modalClsAlt})|\\[role\\s*=\\s*["']?(?:alert)?dialog["']?\\])(?![a-z0-9_-])`, 'i');
  const modalClsExactRe = new RegExp(`^(?:${modalClsAlt})$`);
  const cssSegs = /\.css$/i.test(filename) ? [{ text: source, baseOffset: 0 }] : [...source.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/gi)].map(m => ({ text: m[1], baseOffset: m.index + m[0].indexOf('>') + 1 }));
  const borderedClasses = extractBorderedCssClasses(cssSegs.map(s => s.text).join('\n'));
  for (const seg of cssSegs) {
    const css = seg.text.replace(/\/\*[\s\S]*?\*\//g, m => m.replace(/[^\n]/g, ' '));
    if (p.ban_left_accent_bars) {
      for (const m of css.matchAll(/border-left\s*:\s*([2-9]|\d{2,})px\s+solid\s+([^;}\n]+)/gi)) if (!/^(?:transparent|inherit|currentcolor|var\(--(?:border|hairline|line|divider))/i.test(m[2].trim())) add('style-pack', 'style-pack', 'colored-left-border', lineAt(seg.baseOffset + m.index), `thick left-border accent bar (${m[0].trim()})`);
    }
    if (p.anti_slop) {
      for (const rm of css.matchAll(/([^{}]+)\{([^{}]+)\}/g)) {
        const sel = rm[1], body = rm[2], ruleLine = lineAt(seg.baseOffset + rm.index + (sel.match(/^\s*/)?.[0].length || 0)), selParts = sel.split(',').map(s => s.trim()).filter(Boolean), bgAlpha = parseCssBgAlpha(body);
        if (/(?:^|;)\s*cursor\s*:\s*pointer\b/i.test(body) && selParts.some(sp => /(?::disabled|\[disabled\b|\[aria-disabled\s*=\s*["']?true["']?\])/i.test(sp.replace(/:not\([^)]*\)/gi, '')))) add('anti-slop', 'interaction', 'disabled-pointer-cursor', ruleLine, `disabled selector sets cursor:pointer (${sel.trim().slice(0, 60)})`);
        if (bgAlpha !== null) {
          if (selParts.some(sp => !/lightbox|\blb\b|::backdrop|ctx|menu/i.test(sp) && modalCssRe.test(sp)) && bgAlpha < 0.85) add('anti-slop', 'interaction', 'transparent-modal-backdrop', ruleLine, `modal surface low-alpha background (alpha=${bgAlpha.toFixed(2)})`);
          else if (selParts.some(sp => !/ctx|menu/i.test(sp) && /(?:::backdrop|\.(?:modal-backdrop|confirm-scrim|dialog-backdrop))(?![a-z0-9_-])/i.test(sp)) && bgAlpha < 0.15 && !/backdrop-filter\s*:\s*blur/i.test(body)) add('anti-slop', 'interaction', 'transparent-modal-backdrop', ruleLine, `modal scrim transparent (alpha=${bgAlpha.toFixed(2)})`);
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

  if (p.ban_bare_confirm_buttons && !/\.css$/i.test(filename)) for (const m of source.matchAll(/\bconfirmLabel\s*[:=]\s*["'`](OK|Ok|Confirm|Proceed|Yes|Submit)["'`]/g)) add('style-pack', 'style-pack', 'bare-confirm-label', lineAt(m.index), `bare confirmLabel "${m[1]}" without Verb+Target`);
  if (!/\.css$/i.test(filename) && (!/\.(?:js|mjs|ts)$/i.test(filename) || /<[a-zA-Z][a-zA-Z0-9-]*[\s>]/.test(source))) {
    const isCodeFile = /\.(?:js|mjs|ts)$/i.test(filename);
    const markup = source.replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, m => m.replace(/[^\n]/g, ' ')).replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, m => m.replace(/[^\n]/g, ' ')).replace(/<!--[\s\S]*?-->/g, m => m.replace(/[^\n]/g, ' '));
    const stack = [];
    const maxStaticCardWords = opts.maxStaticCardWords ?? p.max_static_card_words ?? null;
    const maxCardElements = opts.maxCardElements ?? p.max_card_elements ?? null;
    const maxCardPills = opts.maxCardPills ?? p.max_card_pills ?? null;
    const maxDecisionOptionWords = opts.maxDecisionOptionWords ?? p.max_decision_option_words ?? (p.ban_sprawling_decision_options ? 24 : null);
    for (const m of markup.matchAll(/<(\/?)([a-zA-Z][a-zA-Z0-9-]*)\b([^>]*?)(\/?)>/g)) {
      const isClose = m[1] === '/', tag = m[2].toLowerCase(), attrs = m[3] || '', selfClose = m[4] === '/' || VOID_TAGS.has(tag);
      if (isClose) {
        for (let i = stack.length - 1; i >= 0; i--) if (stack[i].tag === tag) {
          const popped = stack.splice(i)[0], innerSlice = markup.slice(popped.startIdx, m.index);
          if (popped.isCard) {
            if (maxStaticCardWords != null) {
              const textOnly = innerSlice.replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim(), words = textOnly ? textOnly.split(' ').length : 0;
              if (words > maxStaticCardWords) add('style-pack', 'style-pack', 'card-word-bloat', popped.line, `<${popped.label}> has ${words} words`);
            }
            if (maxCardElements != null && popped.leafCount > maxCardElements) add('style-pack', 'style-pack', 'card-element-bloat', popped.line, `<${popped.label}> has ${popped.leafCount} child elements`);
            if (maxCardPills != null && popped.pillCount > maxCardPills) add('style-pack', 'style-pack', 'excessive-pills', popped.line, `<${popped.label}> has ${popped.pillCount} pill/badge elements (>${maxCardPills})`);
          }
          if (popped.tag === 'button' && !/\$\{/.test(innerSlice)) {
            const bTxt = innerSlice.replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim();
            if (p.ban_bare_confirm_buttons && (popped.isConfirmBtn || stack.some(x => x.inConfirmSurface)) && BARE_CONFIRM_RE.test(bTxt)) add('style-pack', 'style-pack', 'bare-confirm-label', popped.line, `bare modal/confirm button "${bTxt}" without Verb+Target`);
            if (p.ban_row_inline_delete_x && !popped.isHidden && !stack.some(x => x.isMenu) && (ROW_DELETE_BTN_RE.test(bTxt) || (/^(?:delete|remove)\b/i.test(popped.aria) && (!bTxt || /^[×✕✖🗑]$/.test(bTxt))))) { const rowAnc = [...stack].reverse().find(x => x.isListRow); if (rowAnc) rowAnc.hasDelBtn = true; }
          }
          if (p.ban_row_inline_delete_x && popped.isListRow && popped.hasDelBtn) { const listAnc = [...stack].reverse().find(x => x.isListContainer); if (listAnc) listAnc.delRows++; }
          if (p.ban_row_inline_delete_x && popped.isListContainer && popped.delRows >= 3) add('style-pack', 'style-pack', 'repeated-row-delete', popped.line, `<${popped.label}> shows inline delete buttons on ${popped.delRows} sibling rows (>=3)`);
          break;
        }
        continue;
      }
      const tagLine = lineAt(m.index), cls = getAttr(attrs, 'class') || getAttr(attrs, 'className'), label = tag + (cls ? '.' + cls.trim().split(/\s+/)[0] : ''), styleAttr = getAttr(attrs, 'style'), isHidden = isHiddenFormOrUtilityControl(attrs, sourceLines, tagLine);
      if (p.ban_native_select && tag === 'select' && !isHidden) add('style-pack', 'style-pack', 'raw-select', tagLine, 'native <select> element banned by profile');
      if (p.anti_slop && isStaticScrollFadeTrap(tag, attrs, sourceLines, tagLine)) add('anti-slop', 'layout-geometry', 'scroll-fade-trap', tagLine, `inline opacity:0 content (<${tag}>)`);
      for (const anc of stack) { if (anc.isCard && !CONTAINER_TAGS.has(tag)) anc.leafCount++; if (anc.isCard && PILL_CLASS_RE.test(cls)) anc.pillCount++; }
      const isBordered = (CONTAINER_TAGS.has(tag) || tag === 'span' || tag === 'p') && elementHasInlineFullBorder(attrs, borderedClasses), clsList = cls ? cls.trim().split(/\s+/) : [];
      const isModal = tag === 'dialog' || /\brole\s*=\s*["'](?:alert)?dialog["']/i.test(attrs) || clsList.some(c => modalClsExactRe.test(c));
      const inConfirmSurface = isModal || /\b(?:confirm-acts|modal-actions)\b/i.test(cls) || /\b(?:aria-modal\s*=\s*["']true["']|data-confirm-modal)\b/i.test(attrs), isConfirmBtn = /\b(?:data-confirm|data-act\s*=\s*["']go["'])\b/i.test(attrs) || clsList.includes('confirm-btn');
      if (p.ban_bare_confirm_buttons && tag === 'input' && /\btype\s*=\s*["']?(?:submit|button)["']?/i.test(attrs) && (isConfirmBtn || stack.some(x => x.inConfirmSurface))) { const val = getAttr(attrs, 'value').trim(); if (val && !/\$\{/.test(val) && BARE_CONFIRM_RE.test(val)) add('style-pack', 'style-pack', 'bare-confirm-label', tagLine, `bare modal/confirm input "${val}" without Verb+Target`); }
      if (p.anti_slop && (tag === 'button' || tag === 'input') && /(?:^|\s)disabled(?:\s*=|\s|$)|\baria-disabled\s*=\s*["']?true["']?/i.test(attrs) && /(?:^|;)\s*cursor\s*:\s*pointer\b/i.test(styleAttr)) add('anti-slop', 'interaction', 'disabled-pointer-cursor', tagLine, `disabled <${tag}> sets inline cursor:pointer`);
      if (p.anti_slop && isModal && !/lightbox|\blb\b/i.test(`${getAttr(attrs, 'id')} ${cls}`)) { const a = parseCssBgAlpha(styleAttr); if (a !== null && a < 0.85) add('anti-slop', 'interaction', 'transparent-modal-backdrop', tagLine, `<${label}> transparent/low-alpha inline background (alpha=${a.toFixed(2)})`); }
      if (p.anti_slop && isBordered) { const bAnc = stack.filter(x => x.isBordered); if (bAnc.length) add('anti-slop', 'nested-borders', 'nested-border-depth', tagLine, `nested bordered container depth=${bAnc.length + 1}: ${[...bAnc.map(x => x.label), label].join(' > ')}`); }
      if (p.anti_slop && isModal && stack.some(x => x.isModal)) add('anti-slop', 'interaction', 'nested-modals', tagLine, `nested modal <${label}> inside open modal`);
      if (!selfClose) stack.push({ tag, label, line: tagLine, startIdx: m.index + m[0].length, isBordered, isModal, inConfirmSurface, isConfirmBtn, isHidden, aria: getAttr(attrs, 'aria-label') || getAttr(attrs, 'title'), isMenu: /\brole\s*=\s*["']menu["']/i.test(attrs) || clsList.includes('ov-pop'), isListContainer: !isCodeFile && (tag === 'ul' || tag === 'ol' || tag === 'tbody' || clsList.some(c => c === 'list' || c === 'rows' || extraLists.has(c))), isListRow: !isCodeFile && (tag === 'li' || tag === 'tr' || clsList.some(c => c === 'row' || c === 'list-row' || extraRows.has(c))), hasDelBtn: false, delRows: 0, isCard: (tag === 'article' || CARD_CLASS_RE.test(cls)) && !stack.some(x => x.isCard), leafCount: 0, pillCount: 0 });
    }
    const stripTags = s => String(s || '').replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim();
    if ((p.anti_slop || p.ban_ai_buzzwords) && !isCodeFile) for (const tm of markup.replace(/<(pre|code)\b[^>]*>[\s\S]*?<\/\1>/gi, m => m.replace(/[^\n]/g, ' ')).matchAll(/>([^<]+)</g)) {
      const txt = tm[1];
      if (!txt.trim() || /\$\{/.test(txt)) continue;
      if (p.anti_slop && RAW_JSON_UI_RE.test(txt)) add('anti-slop', 'density', 'raw-json-in-ui', lineAt(tm.index + 1), `raw JSON in UI (${txt.trim().slice(0, 48)})`);
      if (p.ban_ai_buzzwords) { const bm = txt.match(AI_BUZZWORD_RE); if (bm) add('style-pack', 'style-pack', 'ai-buzzword-copy', lineAt(tm.index + 1), `AI buzzword ("${bm[0]}")`); }
    }
    if (p.anti_slop) {
      let prevH = null;
      for (const m of markup.matchAll(/<(h[1-6])\b[^>]*>([\s\S]*?)<\/\1>/gi)) {
        const txt = stripTags(m[2]), norm = txt.toLowerCase();
        if (prevH && norm.length >= 3 && prevH.norm === norm && !markup.slice(prevH.end, m.index).replace(/<[^>]+>/g, '').trim()) add('anti-slop', 'density', 'duplicate-adjacent-content', lineAt(m.index), `duplicate adjacent heading "${txt.slice(0, 40)}"`);
        prevH = { norm, end: m.index + m[0].length };
      }
    }
    if (p.ban_redundant_filler_subtitles) {
      const staticToks = s => stripTags(s).toLowerCase().replace(/[^a-z0-9\s]+/g, ' ').split(/\s+/).filter(w => w.length >= 3);
      const rowClsAlt = ['row', 'app-row', 'list-row', ...extraRows].map(escRe).join('|');
      const rowRe = new RegExp(`<(div|li)\\b[^>]*class\\s*=\\s*["'][^"']*\\b(?:${rowClsAlt})\\b[^"']*["'][^>]*>([\\s\\S]*?)<\\/\\1>`, 'gi');
      for (const m of markup.matchAll(rowRe)) {
        const inner = m[2];
        if (/\$\{/.test(inner)) continue;
        const smallM = inner.match(/<small\b[^>]*>([\s\S]*?)<\/small>/i);
        if (!smallM) continue;
        const subTxt = stripTags(smallM[1]), subLow = subTxt.toLowerCase();
        if (subLow.length < 3) continue;
        const pillM = inner.match(/<(?:i|span)\b[^>]*class\s*=\s*["'][^"']*\b(?:pill|badge)\b[^"']*["'][^>]*>([\s\S]*?)<\/(?:i|span)>/i);
        const pillLow = pillM ? stripTags(pillM[1]).toLowerCase() : '';
        if (pillLow.length >= 3 && (subLow === pillLow || subLow.endsWith(` ${pillLow}`) || subLow.includes(`— ${pillLow}`) || subLow.includes(`- ${pillLow}`))) {
          add('style-pack', 'style-pack', 'redundant-row-subtitle', lineAt(m.index), `row subtitle "${subTxt.slice(0, 40)}" repeats adjacent status badge "${pillLow}"`);
          continue;
        }
        const titleM = inner.match(/<(?:strong|b)\b[^>]*>([\s\S]*?)<\/(?:strong|b)>/i) || inner.match(/<span\b[^>]*>([^<]+)<small\b/i);
        const titleLow = titleM ? stripTags(titleM[1]).toLowerCase() : '';
        if (titleLow.length >= 3) {
          const sT = staticToks(subLow), tSet = new Set(staticToks(titleLow));
          const ov = sT.length && tSet.size ? sT.filter(w => tSet.has(w)).length / sT.length : 0;
          if (subLow === titleLow || (sT.length <= 5 && ov >= 0.75)) {
            add('style-pack', 'style-pack', 'redundant-row-subtitle', lineAt(m.index), `row subtitle "${subTxt.slice(0, 40)}" repeats row title "${titleLow.slice(0, 40)}"`);
          }
        }
      }
    }
    if (maxDecisionOptionWords != null) {
      for (const m of markup.matchAll(/<button\b[^>]*\bdata-option\s*=[^>]*>([\s\S]*?)<\/button>/gi)) {
        const inner = m[1];
        if (/\$\{/.test(inner)) continue;
        const words = stripTags(inner).split(/\s+/).filter(Boolean).length;
        const blocks = (inner.match(/<(?:p|div|small|br)\b/gi) || []).length;
        if (words > maxDecisionOptionWords || blocks > 2) {
          add('style-pack', 'style-pack', 'sprawling-decision-options', lineAt(m.index), `decision option button has ${words} words / ${blocks} text blocks (max ${maxDecisionOptionWords} words, <=2 blocks)`);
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

