((control, operation, url) => {
  // Window exposes named DOM elements even in an isolated world.
  const key = Symbol.for('decision-browser.matrixReadiness');
  globalThis[key]?.stop();
  if (!control || location.href !== url
      || (operation === 'fill' && !(control instanceof HTMLInputElement || control instanceof HTMLTextAreaElement))
      || (operation === 'select' && !(control instanceof HTMLSelectElement))) return false;

  // This isolated-world hint outlives __matrixSettle. Never use it to admit input.
  const install = (probe, cleanup) => {
    // A cancelled CDP command can leave the document alive without a final stop().
    const timer = setTimeout(() => probe.stop(), 3000);
    probe.stop = () => {
      clearTimeout(timer);
      cleanup?.();
      if (globalThis[key] === probe) delete globalThis[key];
    };
    globalThis[key] = probe;
    return true;
  };
  const combo = operation === 'fill' && control.closest('[role="combobox"]');
  const owner = combo || control;
  const select = operation === 'select' && control instanceof HTMLSelectElement;
  const reference = () => {
    const ids = new Set();
    for (const node of [owner, control]) {
      for (const attr of ['aria-controls', 'aria-owns']) {
        const id = node.getAttribute(attr);
        if (!id) continue;
        if (id.length > 256 || /\s/.test(id)) return null;
        ids.add(id);
      }
    }
    return ids.size === 1 ? document.getElementById([...ids][0]) : null;
  };
  const region = reference();
  if (!region || region === document.body || region === document.documentElement
      || region.contains(control) || control.getRootNode() !== document) {
    return install({
      before: () => true, sample: () => 'unrelated', matches: () => false,
      progress: () => 'unrelated'
    }) && 'unrelated';
  }

  // Restrict the fast path to a bounded, ordinary light-DOM relationship.
  const ancestry = [];
  for (let node of [control, region]) {
    while (node) {
      if (ancestry.length >= 128 || node.assignedSlot) return false;
      ancestry.push([node, node.parentElement]);
      node = node.parentElement;
    }
  }
  const form = control.form;
  const bound = () => location.href === url && control.isConnected && region.isConnected
    && control.ownerDocument === document && control.form === form && reference() === region
    && (!combo || control.closest('[role="combobox"]') === combo)
    && ancestry.every(([node, parent]) => node.parentElement === parent && !node.assignedSlot);
  const exposed = node => {
    if (node.matches('[hidden],[inert],[aria-hidden="true"],[aria-disabled="true"],:disabled,script,style,template,noscript,details:not([open])')
        || ['password', 'hidden', 'file'].includes(node.type)
        || /(?:^|\s)(?:current-password|new-password|one-time-code|cc-[\w-]+)(?:\s|$)/i.test(node.autocomplete || '')) return false;
    const style = getComputedStyle(node);
    return style.visibility === 'visible' && style.display !== 'none' && Number(style.opacity) > 0;
  };
  const visible = node => {
    const rect = node.getBoundingClientRect();
    const x = rect.x + rect.width / 2, y = rect.y + rect.height / 2;
    return rect.width > 0 && rect.height > 0 && node.contains(document.elementFromPoint(x, y));
  };
  const busy = () => [owner, control, region].some(node => node.getAttribute('aria-busy') === 'true');

  // Read only bounded, rendered text. Never use textContent of a whole subtree.
  const read = () => {
    if (!ancestry.every(([node]) => exposed(node)) || !visible(region)) return null;
    const nodes = [], labels = [];
    const walk = document.createTreeWalker(region, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
    let remaining = 4096, count = 0;
    for (let node = walk.nextNode(); node; node = walk.nextNode()) {
      if (++count > 128) return null;
      if (node.nodeType === Node.ELEMENT_NODE) {
        if (!exposed(node) || node.shadowRoot || node.matches('input,select,textarea,slot')) return null;
        if (combo && node.matches('[role="option"]')) {
          if (nodes.length >= 32 || !visible(node)) return null;
          nodes.push(node);
        }
      } else {
        if (node.length > remaining) return null;
        remaining -= node.length;
        const label = node.data.trim().replace(/\s+/g, ' ');
        if (!label) continue;
        const option = node.parentElement.closest('[role="option"]');
        if (combo && (!option || !nodes.includes(option))) continue;
        const range = document.createRange();
        range.selectNode(node);
        const box = range.getBoundingClientRect();
        if (!box.width || !box.height || box.right <= 0 || box.bottom <= 0
            || box.left >= innerWidth || box.top >= innerHeight) return null;
        labels.push(label);
      }
    }
    if (!labels.length) return null;
    return {nodes, text: labels.join(' ')};
  };

  let armed = false, received = false, expected, previous, latched, lost = false, sawBusy = false;
  const initial = read()?.text;
  // Revealing a pre-rendered result doesn't prove it belongs to this input.
  // Never inspect hidden labels in an attempt to tell old and new results apart.
  const unobserved = (combo || select) && !initial && region.hasChildNodes();
  let ambiguous = false;
  const input = event => {
    if (armed && event.target === control) received = true;
  };
  let recent;
  const changed = records => {
    if (records.length) recent = undefined;
    if (records.length > 128 || (latched && records.length)) {
      lost = true;
      return;
    }
    if (armed && records.some(record => record.attributeName === 'aria-busy'
        && record.oldValue === 'true' && record.target === region)) sawBusy = true;
  };
  const observer = new MutationObserver(changed);
  const attrs = {attributes: true, attributeOldValue: true, attributeFilter:
    ['hidden', 'aria-hidden', 'aria-expanded', 'aria-busy', 'disabled', 'aria-disabled', 'role']};
  observer.observe(region, {...attrs, childList: true, characterData: true, subtree: true});
  observer.observe(owner, attrs);
  control.addEventListener('input', input, true);

  const current = () => {
    changed(observer.takeRecords());
    if (!armed || !bound() || !received || control.value !== expected) return 'invalid';
    if (ambiguous) return 'pending';
    const loading = busy();
    sawBusy ||= loading;
    const open = !combo || owner.getAttribute('aria-expanded') === 'true';
    const result = open && !loading ? read() : null;
    if (!combo && !sawBusy && result?.text === previous) return 'unrelated';
    if ((!combo && !(select && sawBusy)) || !result || result.text === previous
        || result.text === initial) return 'pending';
    return result;
  };
  const same = (a, b) => !!a && typeof b !== 'string' && a.text === b.text
    && a.nodes.length === b.nodes.length && a.nodes.every((node, i) => node === b.nodes[i]);
  const sample = () => {
    const result = current();
    if (lost) return 'lost';
    if (latched) {
      if (same(latched, result)) return 'ready';
      lost = true;
      return 'lost';
    }
    if (typeof result === 'string') return result;
    latched = result;
    return 'ready';
  };
  return install({
    before(value) {
      if (armed || !bound() || typeof value !== 'string') return false;
      observer.takeRecords();
      previous = read()?.text;
      ambiguous = unobserved || ((combo || select) && !previous && region.hasChildNodes());
      sawBusy = busy();
      expected = value;
      armed = true;
      return true;
    },
    sample,
    // Only a bounded waiting hint. A later result can never restore fast-path credit.
    progress() {
      const result = current();
      if (typeof result === 'string' || (lost && result.text === latched?.text)) {
        recent = undefined;
        return result === 'unrelated' ? result : 'pending';
      }
      const stable = same(recent, result);
      recent = result;
      return stable ? 'ready' : 'pending';
    },
    matches: publicText => !!latched && sample() === 'ready'
      && typeof publicText === 'string' && publicText.replace(/\s+/g, ' ').includes(latched.text)
  }, () => {
    observer.disconnect();
    control.removeEventListener('input', input, true);
  });
})
