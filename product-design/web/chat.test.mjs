import test from 'node:test';
import assert from 'node:assert/strict';
import { renderRichOutcomeHtml } from './chat.js';

const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

test('renderRichOutcomeHtml renders clickable dark-mode thumbnail galleries and normalizes hive://file links', () => {
  const md = 'Screenshots:\n- [`shot-1.png`](/api/files/9001) — before\n- [`shot-2.png`](/api/files/9002) — after\n- [`local.png`](hive://file?path=%2FUsers%2Fyou%2Fmy%20shot%20%281%29.png&open=1)\n- [`report.pdf`](/api/files/9003)\n- [Rules](hive://knowledge?tab=rules)';
  const html = renderRichOutcomeHtml(md, esc);
  assert.ok(html.includes('class="ev-gallery"') && html.includes('src="/api/files/9001"') && html.includes('src="/api/files/9002"'));
  assert.ok(html.includes("openLightbox('/api/files/9001','shot-1.png')") && html.includes("openLightbox('/api/files/9002','shot-2.png')"));
  assert.ok(!html.includes('src="/api/files/9003"') && !html.includes('src="hive://'));
  assert.ok(html.includes("openHiveTarget('hive:///Users/you/my%20shot%20(1).png')") && html.includes('title="/Users/you/my shot (1).png"') && html.includes("openHiveTarget('hive://knowledge?tab=rules')"));
  const explicitLocal = renderRichOutcomeHtml('![Preview](hive://file?path=%2FUsers%2Fyou%2Fpreview.png)', esc);
  assert.ok(!explicitLocal.includes('<img') && explicitLocal.includes("openHiveTarget('hive:///Users/you/preview.png')"));
});
