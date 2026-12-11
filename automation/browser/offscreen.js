import { startP2p } from './hive.js';
const send = (m) => chrome.runtime.sendMessage(m);
const node = startP2p({ load: () => send({ p2p: 'load' }), save: (key, value) => send({ p2p: 'save', key, value }), status: (status) => send({ p2p: 'status', status }) });
chrome.runtime.onMessage.addListener((m, _, reply) => {
  if (m.p2p !== 'call') return;
  node.then((n) => n[m.op](...m.args)).then(reply, (e) => reply({ error: String(e?.message || e) }));
  return true;
});
