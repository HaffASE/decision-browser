((terms, viewportOnly = false, hosts, compactTables = false) => {
  // A separate read-only pass. Never install a resolver or assign a control ID.
  const MAX_NODES = 10000;
  const MAX_DEPTH = 128;
  const MAX_TEXT = 1000000;
  const MAX_PROBES = 4096;
  const MAX_SNIPPET = 320;
  const MAX_MATCHES = 6;
  const MAX_BYTES = 96 * 1024;
  const STOP = Symbol('find limit');
  let visited = 0, characters = 0, probes = 0;
  const result = {coverage: 'complete', truncated: false, matches: []};
  const whitespace = /[\p{White_Space}\uFEFF]+/gu;
  const clean = text => text.replace(whitespace, ' ').trim();
  const fold = text => text.normalize('NFC').toLowerCase().normalize('NFC');
  const queries = [...new Set(terms.map(term => fold(clean(term))).filter(Boolean))];
  const queues = queries.map(() => []);
  let overflowSources;

  // Match the body before adding a caption. A column header alone should not
  // cause every row to be selected. Keep distinct DOM records with equal text.
  const offer = (kind, raw, sources, caption) => {
    const body = clean(raw).toWellFormed();
    if (!body) return;
    const key = fold(body);
    const record = {kind, raw, body, key, label: caption?.text || '', sources, caption};
    let matched = false, queued = false;
    for (let i = 0; i < queries.length; i++) {
      const offset = key.indexOf(queries[i]);
      if (offset < 0) continue;
      matched = true;
      if (queues[i].length >= 4) continue;
      queues[i].push({record, offset, term: queries[i]});
      queued = true;
    }
    // Another term can retain the same record even when one queue is full.
    if (matched && !queued && !result.truncated) {
      overflowSources = sources;
      result.truncated = true;
    }
  };

  const range = document.createRange();
  const intersects = rect => rect.width > 0 && rect.height > 0 &&
    (!viewportOnly || (rect.bottom > 0 && rect.top < innerHeight && rect.right > 0 && rect.left < innerWidth));
  const rendered = (node, start, end, parts) => {
    if (start >= end) return;
    // Bound the number of line boxes a single layout probe may materialize.
    if (end - start > 4096) {
      let mid = (start + end) >>> 1;
      if (node.data.codePointAt(mid - 1) > 0xffff) mid++;
      rendered(node, start, mid, parts);
      rendered(node, mid, end, parts);
      return;
    }
    if (++probes > MAX_PROBES) throw STOP;
    range.setStart(node, start);
    range.setEnd(node, end);
    if (!viewportOnly) {
      // For the document scan we only need non-empty layout, not every line box.
      if (intersects(range.getBoundingClientRect())) parts.push(node.substringData(start, end - start));
      return;
    }
    const rects = Array.from(range.getClientRects());
    if (!rects.some(intersects)) return;
    // For the viewport control arm a text node may straddle a screen edge.
    let middle = start + Math.floor((end - start) / 2);
    if (middle > start && node.data.codePointAt(middle - 1) > 0xffff) middle++;
    if (middle === end || middle === start ||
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
    const sources = block.sources;
    block.sources = [];
    offer(block.kind, raw, sources, block.label);
    return caption(raw, sources);
  };
  const block = (kind, label) => ({kind, label, parts: [], sources: []});
  const caption = (text, sources) => text.length <= 96 && text.trim()
    ? {text: text.toWellFormed(), sources} : null;
  const finishRow = (table, row) => {
    const raw = row.cells.map(cell => cell.parts.join('')).join(' | ');
    const sources = row.cells.flatMap(cell => cell.sources);
    if (row.ambiguous) table.headers = null;
    const header = row.cells.length && row.cells.every(cell => cell.header);
    const labels = table.headers;
    const label = !header && labels?.length === row.cells.length ? labels.caption : null;
    offer('row', raw, sources, label);
    if (header && table.headers !== null) {
      const title = caption(raw, sources);
      if (title && row.cells.length >= 3) title.columns = row.cells.length;
      table.headers = {length: row.cells.length, caption: title};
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
      const before = parent.block.parts.length;
      rendered(node, 0, node.length, parent.block.parts);
      if (hosts && before !== parent.block.parts.length) parent.block.sources.push(node);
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
      const title = flush(state.block);
      if (heading) {
        parent.heading = title;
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
  const anchorFor = (body, offset) => {
    let low = 0, high = body.length;
    // A contraction before the hit can cancel an expansion after it.
    if (/[^\x00-\x7f]/.test(body)) {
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
  // Take 255 scalar neighbours in each representation independently. NFC
  // can contract three Hangul jamo into one syllable after the snippet edge.
  const halo = (text, start, end) => {
    const left = [...text.slice(Math.max(0, start - 510), start)].slice(-255).join('');
    const right = [...text.slice(end, end + 510)].slice(0, 255).join('');
    return (left + text.slice(start, end) + right).toWellFormed();
  };
  const privacyWindows = (body, key, start, end) => {
    const nfc = body.normalize('NFC');
    if (!start && end === body.length) return [nfc, key];
    if (/^[\x00-\x7f]*$/.test(body)) return [halo(nfc, start, end), halo(key, start, end)];
    // Include the complete graphemes touching either edge, then verify
    // transformed offsets against the whole record before trusting them.
    const segments = new Intl.Segmenter().segment(body);
    const last = segments.containing(end - 1);
    start = segments.containing(start).index;
    end = last.index + last.segment.length;
    if (end - start > MAX_BYTES) return null;
    const parts = [body.slice(0, start), body.slice(start, end), body.slice(end)];
    const composed = parts.map(part => part.normalize('NFC'));
    if (composed.join('') !== nfc) return null;
    const folded = composed.map(part => part.toLowerCase().normalize('NFC'));
    // Default lowercasing may choose a different final sigma at a cut.
    // Its width is unchanged. Always read actual letters from the full key.
    if (folded.join('').replace(/ς/g, 'σ') !== key.replace(/ς/g, 'σ')) return null;
    return [halo(nfc, composed[0].length, nfc.length - composed[2].length),
      halo(key, folded[0].length, key.length - folded[2].length)];
  };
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
  // Bind each value to its column only after matching, without changing
  // the literal search or inferring columns from an incomplete snippet.
  const pairColumns = (label, body, count) => {
    const headers = label.split('|').map(clean);
    const cells = body.split('|').map(clean);
    if (headers.length !== count || cells.length !== count
        || !headers.every(Boolean) || !cells.every(Boolean)) return null;
    const paired = cells.map((value, i) => headers[i] + ': ' + value).join(' | ');
    return [...paired].length <= MAX_SNIPPET ? paired : null;
  };
  const excerpt = ({record: {raw, body, key, kind, label, caption}, offset, term}) => {
    const prefix = label ? clean(label) + ' — ' : '';
    const room = MAX_SNIPPET - [...prefix].length;
    let start = 0, end = body.length;
    if (body.length > room) {
      const anchor = anchorFor(body, offset);
      const before = [...body.slice(Math.max(0, anchor - 2 * room), anchor)].slice(-room);
      const after = [...body.slice(anchor, anchor + 2 * room)].slice(0, room);
      const left = Math.min(before.length, Math.max(room - after.length, Math.floor(room / 3)));
      start = anchor - before.slice(before.length - left).join('').length;
      end = anchor + after.slice(0, room - left).join('').length;
    }
    const text = body.slice(start, end);
    const hit = fold(text);
    if (!hit.includes(term)) return null;
    if (start || end !== body.length) result.truncated = true;
    const margins = privacyWindows(body, key, start, end);
    if (!margins) return null;
    const [nfc, folded] = margins;
    const local = prefix + halo(body, start, end);
    const paired = caption?.columns && !start && end === body.length
      ? pairColumns(label, body, caption.columns) : null;
    const shown = paired || prefix + text;
    const checks = new Set([local, prefix.normalize('NFC') + nfc, fold(prefix) + folded,
      shown.normalize('NFC'), fold(shown)]);
    return {hit, paired, item: {kind, text: shown,
      raw: (label ? label + ' — ' : '') + sourceWindow(raw, body, start, end),
      normalized: [...checks].join('\n')}};
  };
  // A light child of a closed root has assignedSlot === null, even under an
  // inert slot. Ask Chrome to attest only the ancestry of the selected text.
  // Shallow CDP descriptors carry attributes. Reserve at most 32 KiB locally
  // for those descriptors and suppress the projection if proof won't fit.
  const checked = new WeakSet();
  let metadata = 32 * 1024;
  const attest = source => {
    for (let el = source; el && !checked.has(el);
      el = el.assignedSlot || el.parentNode || (el instanceof ShadowRoot && el.host)) {
      checked.add(el);
      if (!(el instanceof HTMLElement) || el.shadowRoot) continue;
      if (!/^(article|aside|blockquote|body|div|footer|h[1-6]|header|main|nav|p|section|span)$/.test(el.localName)
          && !el.localName.includes('-')) continue;
      metadata -= 640 + 6 * el.localName.length;
      if (metadata < 0 || el.attributes.length > 128) return false;
      for (const attribute of el.attributes) {
        metadata -= 8 + 6 * (attribute.name.length + attribute.value.length);
        if (metadata < 0) return false;
      }
      hosts.add(el);
    }
    return true;
  };
  const selected = new Map();
  const sources = [];
  const represented = new Set();
  if (hosts && overflowSources && !overflowSources.every(attest)) return null;
  const encoder = new TextEncoder();
  let bytes = 128;
  for (let rank = 0; rank < 4; rank++) {
    for (const queue of queues) {
      const candidate = queue[rank];
      if (!candidate) continue;
      const windows = selected.get(candidate.record) || [];
      if (windows.some(text => text.includes(candidate.term))) continue;
      if (result.matches.length === MAX_MATCHES && result.truncated) return result;
      if (hosts && (!candidate.record.sources.every(attest)
          || (candidate.record.caption && !candidate.record.caption.sources.every(attest)))) {
        return null;
      }
      if (result.matches.length === MAX_MATCHES) {
        result.truncated = true;
        continue;
      }
      const window = excerpt(candidate);
      if (!window) {
        result.coverage = 'partial';
        continue;
      }
      const {hit, item} = window;
      // The combined snapshot is itself a JSON string in CDP's deep result.
      const size = encoder.encode(JSON.stringify(JSON.stringify(item))).length + 1;
      if (bytes + size > MAX_BYTES) {
        result.truncated = true;
        continue;
      }
      bytes += size;
      windows.push(hit);
      selected.set(candidate.record, windows);
      result.matches.push(item);
      sources.push(candidate.record.sources);
      if (compactTables && window.paired) {
        const header = fold(clean(candidate.record.label));
        const shown = fold(item.text);
        if (queries.every(q => !header.includes(q) || shown.includes(q))) {
          represented.add(candidate.record.caption.sources);
        }
      }
    }
  }
  // A paired row already carries its complete heading and privacy windows.
  // Compare source identity, not text: other tables may use the same labels.
  // Leave incomplete scans and the original selection limits untouched.
  if (represented.size && !result.truncated && result.coverage === 'complete') {
    result.matches = result.matches.filter((_, i) => !represented.has(sources[i]));
  }
  return result;
})
