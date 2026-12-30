// Shared browser extension composer helpers (decoupled from product-design/web/chat.js).
export const MAX_ATTACHMENT = 25 * 1024 * 1024;
export const sendsOnEnter = (e) => Boolean(e && e.key === 'Enter' && !e.shiftKey && !e.isComposing);
