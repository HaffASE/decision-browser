((terms, viewportOnly = false) => {
  // A separate read-only pass. Never install a resolver or assign a control ID.
  const MAX_NODES = 10000;
  const MAX_DEPTH = 128;
  const MAX_TEXT = 1000000;
  const MAX_PROBES = 4096;
  const MAX_SNIPPET = 320;
  const MAX_MATCHES = 6;
  const MAX_BYTES = 128 * 1024;
  const STOP = Symbol('find limit');
  let visited = 0, characters = 0, probes = 0;
  const result = {coverage: 'complete', truncated: false, matches: []};
  const whitespace = /[\p{White_Space}\uFEFF]+/gu;
  const clean = text => text.replace(whitespace, ' ').trim();
  const fold = text => text.normalize('NFC').toLowerCase().normalize('NFC');
  const queries = [...new Set(terms.map(term => fold(clean(term))).filter(Boolean))];
  const queues = queries.map(() => []);

  // Match the body before adding a caption. A column header alone should not
  // cause every row to be selected. Keep distinct DOM records with equal text.
  const offer = (kind, raw, label = '') => {
    const body = clean(raw).toWellFormed();
    if (!body) return;
    const key = fold(body);
    const record = {kind, raw, body, key, label};
    for (let i = 0; i < queries.length; i++) {
      const offset = key.indexOf(queries[i]);
      if (offset < 0) continue;
      if (queues[i].length < 4) queues[i].push({record, offset, term: queries[i]});
      else result.truncated = true;
    }
  };

  const range = document.createRange();
  const intersects = rect => rect.width > 0 && rect.height > 0 &&
    (!viewportOnly || (rect.bottom > 0 && rect.top < innerHeight && rect.right > 0 && rect.left < innerWidth));
  const rendered = (node, start, end, parts) => {
    if (start >= end) return;
    if (++probes > MAX_PROBES) throw STOP;
    range.setStart(node, start);
    range.setEnd(node, end);
    const rects = Array.from(range.getClientRects());
    if (!rects.some(intersects)) return;
    // For the viewport control arm a text node may straddle a screen edge.
    let middle = start + Math.floor((end - start) / 2);
    if (middle > start && node.data.codePointAt(middle - 1) > 0xffff) middle++;
    if (!viewportOnly || middle === end || middle === start ||
        rects.every(r => r.top >= 0 && r.left >= 0 && r.bottom <= innerHeight && r.right <= innerWidth)) {
      parts.push(node.substringData(start, end - start));
    } else {
      rendered(node, start, middle, parts);
      rendered(node, middle, end, parts);
    }
  };

  const excluded = new Set(['head', 'script', 'style', 'noscript', 'template', 'iframe',
    'object', 'embed', 'canvas', 'input', 'textarea', 'select', 'option', 'optgroup', 'datalist']);
  const publicStyle = element => {
    if (excluded.has(element.localName) || element.hasAttribute('hidden') || element.hasAttribute('inert')
      || element.getAttribute('aria-hidden')?.toLowerCase() === 'true' || element.isContentEditable
      || ['password', 'file', 'hidden'].includes(element.type)
      || /(?:^|\s)(?:current-password|new-password|one-time-code|cc-[\w-]+)(?:\s|$)/i
        .test(element.getAttribute('autocomplete') || '')) return null;
    const style = getComputedStyle(element);
    return style.display === 'none' || style.visibility !== 'visible' || Number(style.opacity) === 0
      || style.contentVisibility === 'hidden' ? null : style;
  };

  const seen = new WeakSet();
  const flush = block => {
    const raw = block.parts.join('');
    block.parts.length = 0;
    offer(block.kind, raw, block.label);
    return raw;
  };
  const block = (kind, label = '') => ({kind, label, parts: []});
  const caption = text => text.length <= 96 && text.trim() ? text.toWellFormed() : '';
  const finishRow = (table, row) => {
    const raw = row.cells.map(cell => cell.parts.join('')).join(' | ');
    if (row.ambiguous) table.headers = null;
    const header = row.cells.length && row.cells.every(cell => cell.header);
    const labels = table.headers;
    const label = !header && labels?.length === row.cells.length ? labels.text : '';
    offer('row', raw, label);
    if (header && table.headers !== null) {
      table.headers = {length: row.cells.length, text: caption(raw)};
    }
  };
  // Repeated short, similarly shaped panels often have one child for the
  // product name, another for the field and a third for its value.
  const repeatingPanel = element => {
    if (element.localName !== 'div' || element.childElementCount < 2 || element.childElementCount > 8
        || !element.parentNode || element.parentNode.childNodes.length > MAX_NODES) return false;
    return [element.previousElementSibling, element.nextElementSibling].some(peer =>
      peer?.localName === 'div' && peer.childElementCount === element.childElementCount
      && peer.firstElementChild.localName === element.firstElementChild.localName
      && peer.lastElementChild.localName === element.lastElementChild.localName);
  };
  const walk = (node, depth, parent) => {
    if (++visited > MAX_NODES || depth > MAX_DEPTH) throw STOP;
    if (seen.has(node)) return;
    seen.add(node);
    if (node.nodeType === Node.TEXT_NODE) {
      characters += node.length;
      if (characters > MAX_TEXT) throw STOP;
      rendered(node, 0, node.length, parent.block.parts);
      return;
    }
    if (!(node instanceof Element)) return;
    const tag = node.localName;
    const cell = tag === 'td' || tag === 'th';
    const style = publicStyle(node);
    if (!style) {
      if (cell && parent.row) parent.row.ambiguous = true;
      return;
    }
    if (tag === 'br') {
      parent.block.parts.push(' ');
      return;
    }
    const state = {...parent};
    const heading = /^h[1-6]$/.test(tag);
    const item = tag === 'li' || tag === 'article' || node.getAttribute('role') === 'listitem'
      || repeatingPanel(node);
    const boundary = ['block', 'flex', 'grid', 'flow-root', 'list-item', 'table', 'table-row'].includes(style.display);
    const start = (kind, label) => {
      if (parent.block.kind !== 'cell') flush(parent.block);
      state.block = block(kind, label);
    };
    if (tag === 'table') {
      start('paragraph');
      state.table = {};
      state.row = null;
    } else if (tag === 'tr' && state.table) {
      start('paragraph');
      state.row = {cells: [], ambiguous: false};
    } else if (cell && state.row) {
      state.block = block('cell');
      state.block.header = tag === 'th' && (!node.scope || node.scope === 'col');
      state.row.cells.push(state.block);
      if (node.rowSpan !== 1 || node.colSpan !== 1 || node.hasAttribute('headers')
          || (node.scope && node.scope !== 'col' && state.row.cells.length > 1))
        state.row.ambiguous = true;
    } else if (state.block.kind === 'cell' || (state.block.kind === 'item' && !item)) {
      if (boundary) state.block.parts.push(' ');
    } else if (item) {
      start('item');
      state.heading = '';
    } else if (heading || boundary) {
      start(heading ? 'heading' : 'paragraph', heading ? '' : state.heading);
    }
    // Assigned nodes are direct children of a host we already checked. Walking
    // the composed tree also checks the slot and its shadow-side ancestors.
    if (node.shadowRoot) {
      if (++visited > MAX_NODES) throw STOP;
    }
    let children = (node.shadowRoot || node).childNodes;
    if (node instanceof HTMLSlotElement) {
      if (node.getRootNode().host?.childNodes.length > MAX_NODES) throw STOP;
      const assigned = node.assignedNodes();
      if (assigned.length) children = assigned;
    }
    let summarySeen = false;
    for (const child of children) {
      if (tag === 'details' && !node.open) {
        if (summarySeen || child.localName !== 'summary') {
          if (++visited > MAX_NODES) throw STOP;
          continue;
        }
        summarySeen = true;
      }
      walk(child, depth + 1, state);
    }
    if (tag === 'tr' && state.table) finishRow(state.table, state.row);
    if (state.block === parent.block) {
      if (boundary) state.block.parts.push(' ');
    } else if (state.block.kind !== 'cell') {
      const raw = flush(state.block);
      if (heading) {
        parent.heading = caption(raw);
        parent.block.label = parent.heading;
      }
    }
  };
  try {
    const root = {block: block('paragraph'), heading: ''};
    if (document.documentElement) walk(document.documentElement, 1, root);
    flush(root.block);
  } catch (error) {
    if (error !== STOP) throw error;
    // Never export a half-read block whose remaining privacy context is unknown.
    result.coverage = 'partial';
  }

  // Folding can change string length, for example a decomposed accent.
  // Halve the remaining interval each time so work is linear even on a
  // long node. Verify the literal in the selected window before exporting.
  const anchorFor = (body, key, offset) => {
    let low = 0, high = body.length;
    if (body.length !== key.length) {
      while (high - low > 32) {
        const mid = Math.floor((low + high) / 2);
        const size = fold(body.slice(low, mid)).length;
        if (size > offset) high = mid;
        else {
          low = mid;
          offset -= size;
        }
      }
    }
    const anchor = Math.min(high, low + offset);
    return anchor > 0 && body.codePointAt(anchor - 1) > 0xffff ? anchor - 1 : anchor;
  };
  // A blocked literal can be up to 256 Unicode scalars. For an exposed
  // edge keep at least 255 neighbours (up to two UTF-16 units per scalar).
  const halo = (text, start, end) =>
    text.slice(Math.max(0, start - 510), end + 510).toWellFormed();
  const sourceWindow = (raw, body, start, end) => {
    if (raw.length !== body.length) {
      // Invert whitespace collapsing once, retaining full runs at the edges.
      for (const run of raw.matchAll(whitespace)) {
        if (run.index > end) break;
        const removed = run[0].length - (run.index === 0 ? 0 : 1);
        if (run.index < start) start += removed;
        end += removed;
      }
    }
    return halo(raw, start, end);
  };
  const excerpt = ({record: {raw, body, key, kind, label}, offset, term}) => {
    const prefix = label ? clean(label) + ' — ' : '';
    const room = MAX_SNIPPET - [...prefix].length;
    let start = 0, end = body.length;
    if (body.length > room) {
      const anchor = anchorFor(body, key, offset);
      const before = [...body.slice(Math.max(0, anchor - 2 * room), anchor)].slice(-room);
      const after = [...body.slice(anchor, anchor + 2 * room)].slice(0, room);
      const left = Math.min(before.length, Math.max(room - after.length, Math.floor(room / 3)));
      start = anchor - before.slice(before.length - left).join('').length;
      end = anchor + after.slice(0, room - left).join('').length;
    }
    const text = body.slice(start, end);
    if (!fold(text).includes(term)) return null;
    if (start || end !== body.length) result.truncated = true;
    // Only kind and text are model-facing. Retain both representations around
    // each exposed edge for the host's blocked-literal check (up to 256 scalars).
    const local = prefix + halo(body, start, end);
    return {kind, text: prefix + text,
      raw: (label ? label + ' — ' : '') + sourceWindow(raw, body, start, end),
      normalized: local + '\n' + fold(local)};
  };
  const selected = new Map();
  const encoder = new TextEncoder();
  let bytes = 128;
  for (let rank = 0; rank < 4; rank++) {
    for (const queue of queues) {
      const candidate = queue[rank];
      if (!candidate) continue;
      const windows = selected.get(candidate.record) || [];
      if (windows.some(text => text.includes(candidate.term))) continue;
      if (result.matches.length === MAX_MATCHES) {
        result.truncated = true;
        continue;
      }
      const item = excerpt(candidate);
      if (!item) {
        result.coverage = 'partial';
        continue;
      }
      const size = encoder.encode(JSON.stringify(item)).length + 1;
      if (bytes + size > MAX_BYTES) {
        result.truncated = true;
        continue;
      }
      bytes += size;
      windows.push(fold(item.text));
      selected.set(candidate.record, windows);
      result.matches.push(item);
    }
  }
  return result;
})
