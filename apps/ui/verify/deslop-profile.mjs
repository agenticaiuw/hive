#!/usr/bin/env node
// Deterministic zero-dependency Anti-AI-Slop UI verifier (DOM/CSS + static HTML/CSS/JS/Svelte/TSX/Vue/Swift).
// Built-In Universal Structural/Layout/A11y Checks (ON BY DEFAULT; safe for both light & dark UIs):
//   nested-borders, density (duplicate/raw-json/multi-label), layout-geometry, interaction
// Configurable Style Profile Knobs (OFF BY DEFAULT; supplied via --profile <json> or flags):
//   style-pack (taste bans, density budgets, selector overrides, palette/typography/ornamentation rules)
// Opt-out: --disable-anti-slop or HIVE_ANTI_SLOP=0.
import fs from 'node:fs';
import path from 'node:path';

export const CHECK_GROUPS = ['nested-borders', 'density', 'layout-geometry', 'interaction', 'style-pack'];
export const DEFAULT_PROFILE = Object.freeze({
  anti_slop: true, max_bg_luminance: null, banned_hue_bands: [],
  ban_middle_dot: false, ban_native_select: false, ban_uppercase_eyebrows: false,
  ban_gradients: false, ban_glows: false, ban_emoji_sparkles: false, ban_curved_charts: false,
  ban_button_arrows: false, ban_zero_padded_markers: false, max_primary_buttons: null,
  max_font_sizes: null, ban_mono_nav: false, ban_unstyled_scrollbars: false,
  ban_left_accent_bars: false, ban_bare_confirm_buttons: false, ban_row_inline_delete_x: false,
  ban_ai_buzzwords: false, ban_redundant_filler_subtitles: false, ban_sprawling_decision_options: false,
  max_decision_option_words: null, max_card_words: null, max_static_card_words: null,
  max_section_words: null, max_card_elements: null, max_card_pills: null,
  max_viewport_controls: null, max_card_bordered_boxes: null, max_row_lines: null,
  routine_badge_ratio_threshold: null, row_selectors: [], list_selectors: [], modal_selectors: [],
});
export const STYLE_PACKS = Object.freeze({
  none: Object.freeze({ ...DEFAULT_PROFILE }),
});

export const UI_EXT_RE = /\.(?:html|htm|css|js|mjs|jsx|ts|tsx|svelte|vue|swift)$/i;
export const VOID_TAGS = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr']);
export const CONTAINER_TAGS = new Set(['div', 'section', 'article', 'aside', 'main', 'nav', 'header', 'footer', 'ul', 'ol', 'li', 'dl', 'details', 'figure', 'fieldset', 'form', 'blockquote', 'dialog', 'table']);
export const CARD_CLASS_RE = /\b(?:card|panel|box|tile|sheet|modal|dialog|row|list-row|item-card|approval-card|summary-card)\b/i;
export const PILL_CLASS_RE = /\b(?:badge|pill|tag|chip)\b/i;
export const EMOJI_RE = /[\u{1F300}-\u{1FAFF}\u2728\u2B50\u26A1\u2705\u274C\u274E\u26A0\u2764\uFE0F]/u;
export const BARE_CONFIRM_RE = /^(?:ok|confirm|proceed|yes|submit)$/i, ROW_DELETE_BTN_RE = /^(?:[×✕✖]|delete|remove)$/i;
export const RAW_JSON_UI_RE = /\{\s*"[^"\n]{1,60}"\s*:\s*(?:"[^"\n]*"|-?\d+(?:\.\d+)?|true|false|null|\[|\{)\s*,\s*"[^"\n]{1,60}"\s*:/;
export const AI_BUZZWORD_RE = /\b(?:delve\s+into|tapestry\s+of|unlock\s+the\s+power\s+of|revolutionize\s+your|seamless\s+synergy|elevate\s+your\s+workflow|game-changing|cutting-edge\s+ai-powered)\b/i;
export const normGrp = g => (!g || g === 'all') ? 'all' : g === 'ornamentation' ? 'style-pack' : g;
export function parseCssBgAlpha(body) {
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
function flattenDesignPack(raw) {
  if (!raw || typeof raw !== 'object') return {};
  const b = raw.borders_and_layout || {}, c = raw.controls_and_interaction || {}, t = raw.typography || {}, o = raw.ornamentation_and_copy || {}, d = raw.density || {};
  const mapped = {
    ban_left_accent_bars: b.ban_left_accent_bars, max_card_bordered_boxes: b.max_card_bordered_boxes,
    ban_native_select: c.ban_native_select, max_primary_buttons: c.max_primary_buttons_per_view, ban_row_inline_delete_x: c.ban_row_inline_delete_x,
    max_font_sizes: t.max_font_sizes, ban_uppercase_eyebrows: t.ban_uppercase_eyebrows, ban_mono_nav: t.ban_mono_nav_controls,
    ban_middle_dot: o.ban_middle_dot_separators, ban_button_arrows: o.ban_button_arrows, ban_zero_padded_markers: o.ban_decorative_step_numbers,
    ban_bare_confirm_buttons: o.ban_bare_confirm_buttons, ban_redundant_filler_subtitles: o.ban_redundant_filler_subtitles, ban_ai_buzzwords: o.ban_ai_buzzwords,
    max_card_words: d.max_card_words, max_static_card_words: d.max_static_card_words, max_section_words: d.max_section_words,
    max_card_elements: d.max_card_elements, max_card_pills: d.max_card_pills, max_viewport_controls: d.max_viewport_controls,
    max_row_lines: d.max_row_lines, routine_badge_ratio_threshold: d.routine_badge_ratio_threshold, max_decision_option_words: d.max_decision_option_words,
  };
  return Object.fromEntries(Object.entries(mapped).filter(([, v]) => v !== undefined));
}
export function resolveProfile(opts = {}, env = process.env) {
  let raw = opts.profile;
  if (typeof raw === 'string' && raw.trim()) raw = raw.trim().startsWith('{') ? JSON.parse(raw) : JSON.parse(fs.readFileSync(path.resolve(raw), 'utf8'));
  const pack = opts.stylePack || raw?.style_pack || raw?.base || 'none';
  if (!STYLE_PACKS[pack]) throw new Error(`Unknown style pack "${pack}". Expected: ${Object.keys(STYLE_PACKS).join(', ')}`);
  const merged = { ...STYLE_PACKS[pack], ...flattenDesignPack(raw), ...(raw && typeof raw === 'object' ? raw : {}), ...(opts.profileOverrides || {}) };
  merged.banned_hue_bands = Array.isArray(merged.banned_hue_bands) ? [...merged.banned_hue_bands] : [];
  for (const k of ['row_selectors', 'list_selectors', 'modal_selectors']) merged[k] = Array.isArray(merged[k]) ? merged[k].filter(s => typeof s === 'string' && s.trim()).map(s => s.trim()) : [];
  merged.anti_slop = !isAntiSlopDisabled({ disableAntiSlop: opts.disableAntiSlop, profile: merged }, env);
  return merged;
}
export const hasActiveStyleKnobs = p => Boolean(
  p.max_bg_luminance != null || p.banned_hue_bands?.length || p.ban_middle_dot || p.ban_native_select || p.ban_uppercase_eyebrows
  || p.ban_gradients || p.ban_glows || p.ban_emoji_sparkles || p.ban_curved_charts || p.ban_button_arrows || p.ban_zero_padded_markers
  || p.max_primary_buttons != null || p.max_font_sizes != null || p.ban_mono_nav || p.ban_unstyled_scrollbars
  || p.ban_left_accent_bars || p.ban_bare_confirm_buttons || p.ban_row_inline_delete_x || p.ban_ai_buzzwords
  || p.ban_redundant_filler_subtitles || p.ban_sprawling_decision_options || p.max_decision_option_words != null
  || p.max_card_words != null || p.max_static_card_words != null || p.max_section_words != null || p.max_card_elements != null
  || p.max_card_pills != null || p.max_viewport_controls != null || p.max_card_bordered_boxes != null || p.max_row_lines != null
  || p.routine_badge_ratio_threshold != null
);
export function parseHexRgb(hex) {
  const h = String(hex || '').replace(/^#|^0x/i, '');
  if (!/^[0-9a-f]+$/i.test(h)) return null;
  if (h.length === 3) return [parseInt(h[0] + h[0], 16), parseInt(h[1] + h[1], 16), parseInt(h[2] + h[2], 16)];
  return (h.length === 6 || h.length === 8) ? [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16)] : null;
}
export const rgbLum = ([r, g, b]) => { const f = v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
export function rgbInBand([r, g, b], band) {
  const rn = r / 255, gn = g / 255, bn = b / 255, mx = Math.max(rn, gn, bn), mn = Math.min(rn, gn, bn), d = mx - mn;
  if (d < 1e-6) return false;
  const l = (mx + mn) / 2, s = d / (1 - Math.abs(2 * l - 1));
  let h = mx === rn ? ((gn - bn) / d) % 6 : mx === gn ? (bn - rn) / d + 2 : (rn - gn) / d + 4;
  h = (h * 60 + 360) % 360;
  const lo = band.min_hue ?? 0, hi = band.max_hue ?? 360;
  return (lo <= hi ? (h >= lo && h <= hi) : (h >= lo || h <= hi)) && s >= (band.min_sat ?? 0.35) && l >= (band.min_lum ?? 0.25) && l <= (band.max_lum ?? 0.85);
}

