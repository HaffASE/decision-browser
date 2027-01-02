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
  let visited = 0, characters = 0, probes = 0, renderedSources = 0;
  const result = {coverage: 'complete', truncated: false, matches: []};
  const whitespace = /[\p{White_Space}\uFEFF]+/gu;
  const clean = text => text.replace(whitespace, ' ').trim();
  const fold = text => text.normalize('NFC').toLowerCase().normalize('NFC');
  const queries = [...new Set(terms.map(term => fold(clean(term))).filter(Boolean))];
  const queues = queries.map(() => []);
  let overflowSources;

  // Match the body before adding a caption. A column header alone should not
  // cause every row to be selected. Keep distinct DOM records with equal text.
  const offer = (kind, raw, sources, caption, extra = false) => {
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
      const candidate = {record, offset, term: queries[i]};
      queues[i].push(candidate);
      if (extra) return candidate;
      queued = true;
    }
    // Another term can retain the same record even when one queue is full.
    if (!extra && matched && !queued && !result.truncated) {
      overflowSources = sources;
      result.truncated = true;
    }
  };

  const range = document.createRange();
  const probe = () => { if (++probes > MAX_PROBES) throw STOP; };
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
    probe();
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
  const sourceCards = new WeakMap();
  const icons = [];
  const flush = block => {
    const raw = block.parts.join('');
    block.parts.length = 0;
    const sources = block.sources;
    block.sources = [];
    offer(block.kind, raw, sources, block.label);
    // Keep text literals intact, even when an icon splits two inline nodes.
    // Only the icon itself matches. Its nearby public caption is context.
    if (block.icons) {
      const text = fold(clean(raw));
      for (const icon of block.icons) icons.push({...icon, text});
      block.icons = null;
    }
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
  // Only direct, requested alternatives to textless icons. Keep this narrower
  // than document text: the icon must be hit-testable in the current viewport.
  const iconLabel = node => {
    if (node.hasAttribute('aria-labelledby') || node.hasAttribute('tabindex')) return;
    const label = node.getAttribute('aria-label');
    if (!label || label.length > 128) return;
    const key = fold(clean(label));
    if (queries.some(query => key.includes(query))) return label;
  };
  // A literal search may hit part of a number, but that does not make two
  // ratings equal (for example, "4 stars" and "4.4 stars").
  const containsLabel = (text, key) => {
    for (let i = text.indexOf(key); i >= 0; i = text.indexOf(key, i + 1)) {
      if (/^\d/.test(key) && /\d[.,]?$/.test(text.slice(Math.max(0, i - 2), i))) continue;
      const end = i + key.length;
      if (/\d$/.test(key) && /^[.,]?\d/.test(text.slice(end, end + 2))) continue;
      return true;
    }
    return false;
  };
  const composedParent = el => el.assignedSlot || el.parentNode || (el instanceof ShadowRoot && el.host);
  const visibleIcon = (node, item) => {
    probe();
    const rect = node.getBoundingClientRect();
    const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
    if (rect.width <= 0 || rect.height <= 0 || x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) return;
    probe();
    const hit = document.elementFromPoint(x, y);
    for (let el = node; el; el = composedParent(el)) {
      if (!(el instanceof Element)) continue;
      const style = getComputedStyle(el);
      if (style.clipPath !== 'none' || style.clip !== 'auto' || style.maskImage !== 'none'
          || style.filter !== 'none') return;
      if (style.overflowX !== 'visible' || style.overflowY !== 'visible') {
        probe();
        const box = el.getBoundingClientRect();
        if (x < box.left || y < box.top || x >= box.right || y >= box.bottom) return;
      }
    }
    if (hit && node.contains(hit)) return true;
    // A transparent link may cover the entire item while its presentation
    // layer ignores pointer events. Never accept another item's hit target.
    if (!item || !hit?.matches('a[href]') || hit.parentElement !== item
        || hit.childNodes.length > 1 || hit.shadowRoot
        || getComputedStyle(node).pointerEvents !== 'none') return;
    if (hit.firstChild) {
      if (!hit.firstElementChild) return;
      probe();
      const child = hit.firstElementChild.getBoundingClientRect();
      if (x >= child.left && x < child.right && y >= child.top && y < child.bottom) return;
    }
    const link = getComputedStyle(hit);
    if (link.backgroundImage !== 'none' || link.backgroundColor !== 'rgba(0, 0, 0, 0)'
        || link.boxShadow !== 'none' || link.backdropFilter !== 'none'
        || ['::before', '::after'].some(p => getComputedStyle(hit, p).content !== 'none')) return;
    return true;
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
      if (hosts && before !== parent.block.parts.length) {
        parent.block.sources.push(node);
        if (parent.card) sourceCards.set(node, parent.card);
        if (node.data.trim()) {
          renderedSources++;
          if (parent.card) {
            // Keep the first short name until a heading supplies a better one.
            // A link can name a card, but its icons remain ineligible.
            if (!parent.captionBlocked && !parent.card.context && !parent.title) {
              const parts = parent.block.parts;
              if (parts.length === before + 1) parent.card.context = caption(parts[before], [node]);
            }
          }
        }
        if (parent.title && !parent.captionBlocked) {
          parent.title.parts.push(...parent.block.parts.slice(before));
          parent.title.sources.push(node);
        }
      }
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
      if (parent.title && !parent.captionBlocked) parent.title.parts.push(' ');
      return;
    }
    const state = {...parent};
    state.captionBlocked ||= node.matches('button,label,summary,[contenteditable],[tabindex]:not([tabindex="-1"]),[onclick],'
      + '[role="textbox"],[role="searchbox"],[role="combobox"],[role="button"],[role="link"],[role="option"],'
      + '[role="checkbox"],[role="radio"],[role="switch"],[role="menuitem"],[role="tab"]');
    const link = node.matches('a[href]');
    state.control ||= state.captionBlocked || link;
    const heading = /^h[1-6]$/.test(tag);
    const role = node.getAttribute('role');
    const item = tag === 'li' || tag === 'article' || role === 'listitem'
      || repeatingPanel(node);
    if (item || role === 'article') {
      state.card = {node};
      state.title = null;
    }
    const cardHeading = heading || role === 'heading';
    if (hosts && state.card && !state.title && !state.card.hasTitle
        && (cardHeading || (link && !state.card.context)))
      state.title = {parts: [], sources: []};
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
    const before = renderedSources;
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
    if (state.title && state.title !== parent.title) {
      const title = caption(state.title.parts.join(''), state.title.sources);
      if (title) {
        state.title.caption = title;
        state.card.context = title;
        state.card.hasTitle = cardHeading;
      }
    }
    if (hosts && !state.control && (state.block.kind === 'item' || state.block.kind === 'paragraph')
        && before === renderedSources && role === 'img') {
      const {card, block} = state;
      (block.icons ??= []).push({node, card, title: state.title, kind: card ? 'item' : block.kind,
        context: card ? card.context : block.label});
      renderedSources++;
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
  const encoder = new TextEncoder();
  const MAX_METADATA = 32 * 1024;
  let metadata = MAX_METADATA - 2;
  const attest = target => source => {
    for (let el = source; el && !checked.has(el); el = composedParent(el)) {
      checked.add(el);
      if (!(el instanceof HTMLElement) || el.shadowRoot) continue;
      if (!/^(article|aside|blockquote|body|div|footer|h[1-6]|header|main|nav|p|section|span)$/.test(el.localName)
          && !el.localName.includes('-')) continue;
      // Preserve the single-host worst-case limit before encoding. Charge
      // shared ancestors once, using JSON bytes for the attribute pairs.
      let worst = 640 + 6 * el.localName.length;
      metadata -= 320 + 6 * el.localName.length;
      if (metadata < 0 || worst > MAX_METADATA || el.attributes.length > 128) return false;
      for (const attribute of el.attributes) {
        const {name, value} = attribute;
        worst += 8 + 6 * (name.length + value.length);
        if (worst > MAX_METADATA) return false;
        metadata -= encoder.encode(JSON.stringify([name, value])).length + 1;
        if (metadata < 0) return false;
      }
      target.add(el);
    }
    return true;
  };
  const selected = new Map();
  const sources = [];
  const represented = new Set();
  if (hosts && overflowSources && !overflowSources.every(attest(hosts))) return null;
  let bytes = 128;
  function* candidates() {
    for (let rank = 0; rank < 4; rank++) {
      for (const queue of queues) if (queue[rank]) yield queue[rank];
    }
    // Test alternatives only with the remaining search budget. After the
    // first icon, require separate visible cards with their own captions.
    let sampled = 0;
    for (const {node, kind, context, title, card, text} of icons) {
      if (result.matches.length === MAX_MATCHES || sampled === 4) {
        // Mark the unexamined remainder without reading any of its labels.
        result.coverage = 'partial';
        break;
      }
      const name = title?.caption || context;
      if (sampled && (!card || !name || card.sampled)) continue;
      // A masked label must never decide how many geometry probes remain
      // for the next visible card. Check visibility before reading its text.
      try {
        if (!visibleIcon(node, card?.node)) continue;
      } catch (error) {
        if (error !== STOP) throw error;
        result.coverage = 'partial';
        break;
      }
      const label = iconLabel(node);
      if (!label) continue;
      result.coverage = 'partial';
      if ((characters += label.length) > MAX_TEXT) break;
      const key = fold(clean(label));
      if (containsLabel(text, key) || card?.shown?.some(hit => containsLabel(hit, key))) continue;
      const candidate = offer(kind, label, [node], name, true);
      if (!candidate) continue;
      if (card) card.sampled = true;
      sampled++;
      yield {...candidate, extra: true};
    }
  }
  for (const candidate of candidates()) {
    const windows = selected.get(candidate.record) || [];
    if (windows.some(text => text.includes(candidate.term))) continue;
    if (result.matches.length === MAX_MATCHES && result.truncated) return result;
    if (hosts) {
      // Never commit a partial host chain. A failed proof ends this pass,
      // so no later record can reuse a partially checked ancestor.
      const pending = new Set();
      const verify = attest(pending);
      const {sources, caption} = candidate.record;
      if (!sources.every(verify) || (caption && !caption.sources.every(verify)))
        return candidate.extra ? result : null;
      for (const el of pending) hosts.add(el);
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
    // A role=article may span several blocks. Only compare text actually
    // returned for this card, never a matching rating from a sibling.
    if (!candidate.extra && hosts) {
      const nodes = candidate.record.sources;
      const card = sourceCards.get(nodes[0]);
      if (card && nodes.every(node => sourceCards.get(node) === card))
        (card.shown ??= []).push(hit);
    }
    sources.push(candidate.record.sources);
    if (compactTables && window.paired) {
      const header = fold(clean(candidate.record.label));
      const shown = fold(item.text);
      if (queries.every(q => !header.includes(q) || shown.includes(q))) {
        represented.add(candidate.record.caption.sources);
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
