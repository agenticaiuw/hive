import { startTailnet } from './hive.js';
const send = (m) => chrome.runtime.sendMessage(m);
const node = startTailnet({ load: () => send({ tailnet: 'load' }), save: (key, value) => send({ tailnet: 'save', key, value }), status: (status) => send({ tailnet: 'status', status }) });
chrome.runtime.onMessage.addListener((m, _, reply) => {
  if (m.tailnet !== 'call') return;
  node.then((n) => n[m.op](...m.args)).then(reply, (e) => reply({ error: String(e?.message || e) }));
  return true;
});
