// Shared web/mobile/extension attachment composer. Keep drafts until sending succeeds.
export const MAX_ATTACHMENT = 25 * 1024 * 1024;
export function sendsOnEnter(e) { return e.key === 'Enter' && !e.shiftKey && !e.isComposing; }
export function attachments({ root, picker, list, upload, changed = () => {}, error }) {
  let items = [];
  const render = () => {
    list.replaceChildren(...items.map(item => {
      const row = document.createElement('span'); row.className = 'attachment';
      if (item.preview) { const img = document.createElement('img'); img.src = item.preview; img.alt = ''; row.append(img); }
      row.append(document.createTextNode(item.file.name));
      const remove = document.createElement('button'); remove.type = 'button'; remove.textContent = '×'; remove.ariaLabel = `Remove ${item.file.name}`;
      remove.onclick = () => { items = items.filter(x => x !== item); if (item.preview) URL.revokeObjectURL(item.preview); render(); };
      row.append(remove); return row;
    })); changed();
  };
  const add = files => {
    for (const file of files) {
      if (file.size > MAX_ATTACHMENT) { error(`${file.name}: attachments must be 25 MB or smaller`); continue; }
      items.push({ file, preview: file.type.startsWith('image/') ? URL.createObjectURL(file) : null });
    }
    render();
  };
  picker.onchange = () => { add(picker.files); picker.value = ''; };
  root.addEventListener('dragover', e => { if (Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } });
  root.addEventListener('drop', e => { if (e.dataTransfer?.files.length) { e.preventDefault(); add(e.dataTransfer.files); } });
  root.addEventListener('paste', e => { if (e.clipboardData?.files.length) { e.preventDefault(); add(e.clipboardData.files); } });
  return {
    get count() { return items.length; },
    snapshot: () => [...items],
    async text(batch) {
      const paths = [];
      for (const item of batch) {
        if (!item.path) {
          const data = await new Promise((resolve, reject) => { const reader = new FileReader(); reader.onload = () => resolve(reader.result.split(',')[1]); reader.onerror = () => reject(new Error(`Couldn't read ${item.file.name}`)); reader.readAsDataURL(item.file); });
          const result = await upload(item.file.name, data); if (!result.path) throw new Error(`Couldn't upload ${item.file.name}`); item.path = result.path;
        }
        paths.push(`Attachment: ${item.path}`);
      }
      return paths.join('\n');
    },
    clear(batch) { for (const item of batch) if (item.preview) URL.revokeObjectURL(item.preview); items = items.filter(x => !batch.includes(x)); render(); },
    restore(batch) { add(batch.map(x => x.file)); },
  };
}
