(mode => {
  if (!['main', 'text', 'links', 'tables'].includes(mode)) throw new Error('extract_mode_invalid');

  const MAX_NODES = 10000;
  const MAX_CAPTURE = 2000000;
  const STOP = Symbol('extraction node limit');
  const whitespace = /[\p{White_Space}\uFEFF]+/gu;
  const excluded = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'INPUT', 'TEXTAREA',
    'SELECT', 'BUTTON', 'OPTION', 'OPTGROUP', 'DATALIST', 'OUTPUT']);
  const url = location.href;
  let captured = 0;
  const account = text => {
    captured += text.length;
    if (captured > MAX_CAPTURE) throw new Error('extract_capture_limit');
    return text;
  };
  const inline = text => text.replace(whitespace, ' ');
  const lines = text => text.split('\n').map(line => line.trim()).filter(Boolean).join('\n');
  const normalized = parts => {
    if (parts.every(part => typeof part === 'string')) return lines(parts.join(''));
    // Resolve images after their captions, separately for each selected
    // document region, link or cell. Never deduplicate ordinary page text.
    const seen = new Set();
    const output = [];
    let previousImage = false;
    for (const part of parts) {
      const image = typeof part !== 'string';
      let text = part;
      if (image) {
        const {label, owners} = part;
        if (seen.has(label) || owners.some(owner => owner.text === label)) text = ' ';
        else {
          seen.add(label);
          text = part.text;
        }
      }
      // A marker (even a suppressed one) supplies a word boundary. Only
      // remove overlapping padding there, leaving adjacent text nodes alone.
      if ((image || previousImage) && output.at(-1)?.endsWith(' ') && text.startsWith(' '))
        text = text.slice(1);
      if (text) output.push(text);
      previousImage = image;
    }
    return lines(output.join(''));
  };
  account(url);
  const title = inline(account(document.title)).trim();
  let visited = 0;
  let nodeLimit = false;
  let main = null;
  let article = null;
  const body = document.body;
  const bodyText = [];
  const mainText = [];
  const articleText = [];
  const links = [];
  const tables = [];
  const groups = new Map();
  if (mode === 'main' && !body)
    return {url, title, source: 'none', node_limit_reached: false, data: {text: ''}};

  const privateElement = element => ['password', 'file', 'hidden'].includes(element.type)
    || /(?:^|\s)(?:current-password|new-password|one-time-code|cc-[\w-]+)(?:\s|$)/i
      .test(element.autocomplete || element.getAttribute('autocomplete') || '');
  const excludedElement = element => element.hasAttribute('hidden') || element.hasAttribute('inert')
    || privateElement(element) || element.getAttribute('aria-hidden')?.toLowerCase() === 'true'
    || excluded.has(element.tagName);
  const publicStyle = (element, state) => {
    if (!state.public || excludedElement(element)) return null;
    if (state.details && element !== state.details) return null;
    const style = getComputedStyle(element);
    return style.display === 'none' || style.visibility !== 'visible' || Number(style.opacity) === 0
      ? null : style;
  };
  const hasLayout = (element, style) => style.display === 'contents' || element.getClientRects().length > 0;
  const isBlock = style => ['block', 'list-item', 'table-row', 'flow-root', 'flex', 'grid',
    'table', 'table-caption'].includes(style.display);
  const textBuffers = state => {
    if (mode === 'text') return state.inBody ? [bodyText] : [];
    if (mode === 'main') {
      if (main) return state.inMain ? [mainText] : [];
      const buffers = state.inBody ? [bodyText] : [];
      if (state.inArticle) buffers.push(articleText);
      return buffers;
    }
    if (mode === 'links') return state.link ? [state.link.parts] : [];
    return state.cell ? [state.cell.parts] : [];
  };
  const append = (state, text) => {
    const buffers = textBuffers(state);
    for (const parts of buffers) parts.push(account(text));
    if (buffers.length && state.labels)
      for (const owner of Object.values(state.labels)) owner.parts.push(text);
  };
  const appendImage = (state, value) => {
    if (!value) return;
    if (value.length > MAX_CAPTURE - captured) throw new Error('extract_capture_limit');
    const label = inline(value).trim();
    if (!label || /^(image unavailable|spacer|tracking pixel)$/i.test(label)) return;
    const owners = Object.values(state.labels || {});
    if (state.figure) owners.push(state.figure);
    for (const parts of textBuffers(state)) {
      const text = account(` [image: ${label}] `);
      parts.push({label, text, owners});
    }
  };
  const describeImage = (node, state) => {
    if (!textBuffers(state).length || /^(none|presentation)$/i.test(node.getAttribute('role')?.trim())) return;
    const rect = node.getBoundingClientRect();
    if (rect.width < 4 || rect.height < 4) return;
    if (node instanceof HTMLImageElement) {
      // An explicit empty alt marks decoration, even with other metadata.
      appendImage(state, node.getAttribute('alt') ?? node.getAttribute('aria-label'));
    } else {
      const label = node.getAttribute('aria-label');
      if (label?.trim()) appendImage(state, label);
      else state.svgForTitle = node;
    }
  };

  const stack = document.documentElement
    ? [{node: document.documentElement, state: {public: true}, exit: false}] : [];
  try {
    while (stack.length) {
      const entry = stack.pop();
      const node = entry.node;
      if (entry.exit) {
        if (entry.block) append(entry.state, '\n');
        if (entry.labelTarget) entry.labelTarget.text = inline(entry.labelTarget.parts.join('')).trim();
        if (entry.link) entry.link.complete = true;
        if (entry.row) entry.state.table.rows.push(entry.row);
        if (entry.group) entry.group.complete = true;
        if (entry.table) {
          entry.table.complete = true;
          const implicitGroup = groups.get(node);
          if (implicitGroup) implicitGroup.complete = true;
        }
        continue;
      }
      if (visited === MAX_NODES) {
        nodeLimit = true;
        throw STOP;
      }
      visited++;
      const parent = entry.state;
      if (entry.siblings && node.nextSibling)
        stack.push({node: node.nextSibling, state: parent, siblings: true, exit: false});
      if (node.nodeType === Node.TEXT_NODE) {
        if (!parent.public || parent.details || !textBuffers(parent).length) continue;
        if (node.data.length > MAX_CAPTURE - captured) throw new Error('extract_capture_limit');
        const range = document.createRange();
        range.selectNodeContents(node);
        if (Array.from(range.getClientRects()).some(rect => rect.width > 0 && rect.height > 0))
          append(parent, inline(node.data));
        continue;
      }
      if (!(node instanceof Element)) continue;
      // SVG titles are metadata, normally display:none. Read only a direct
      // plain-text title of a visible SVG within this bounded traversal.
      if (node instanceof SVGTitleElement && node.parentNode === parent.svgForTitle) {
        parent.svgForTitle = null;
        if (!excludedElement(node) && node.childNodes.length === 1 && node.firstChild.nodeType === Node.TEXT_NODE)
          appendImage(parent, node.firstChild.data);
        continue;
      }
      let group = parent.group;
      let rowOrdinal;
      if (mode === 'tables' && parent.table && node.tagName === 'TR') {
        if (!group) {
          group = groups.get(node.parentElement);
          if (!group) {
            group = {total: 0, complete: false};
            groups.set(node.parentElement, group);
          }
        }
        rowOrdinal = group.total++;
      }
      const style = publicStyle(node, parent);
      if (!style) continue;
      const layout = hasLayout(node, style);
      if (mode === 'tables' && node.tagName === 'TABLE' && parent.table) continue;
      if (mode === 'main' && layout) {
        if (!main && node.tagName === 'MAIN') main = node;
        if (!article && node.tagName === 'ARTICLE') article = node;
      }
      const state = {...parent, public: true, details: null,
        inBody: parent.inBody || node === body,
        inMain: parent.inMain || node === main,
        inArticle: parent.inArticle || node === article};
      const exit = {node, state, exit: true, block: isBlock(style)};
      // Compare with the same visible text we already capture. Reading
      // textContent here would also include hidden and private descendants.
      // A caption outside the selected link or cell cannot replace its image.
      if (node.tagName === 'FIGURE' && textBuffers(state).length) state.figure = {};
      if (node.tagName === 'FIGCAPTION' && state.figure) {
        exit.labelTarget = state.figure;
      } else if (node.tagName === 'A' || node instanceof SVGSVGElement
        || (mode !== 'links' && ['TD', 'TH'].includes(node.tagName))) {
        exit.labelTarget = {};
      }
      if (exit.labelTarget) {
        // Keep the enclosing link when entering an SVG, and the enclosing
        // caption when entering a link. At most one owner per element type.
        exit.labelTarget.parts = [];
        state.labels = {...parent.labels, [node.localName]: exit.labelTarget};
      }
      if (node.tagName === 'DETAILS' && !node.open) {
        state.details = Array.from(node.children).find(child => child.tagName === 'SUMMARY') || true;
      }
      if (mode === 'links' && node.tagName === 'A' && node.hasAttribute('href') && layout) {
        const link = {parts: [], href: account(node.getAttribute('href')), complete: false};
        links.push(link);
        state.link = link;
        exit.link = link;
      }
      if (mode === 'tables' && node.tagName === 'TABLE' && layout) {
        const table = {rows: [], complete: false};
        tables.push(table);
        state.table = table;
        state.row = null;
        state.cell = null;
        state.group = null;
        exit.table = table;
      }
      if (mode === 'tables' && state.table && ['THEAD', 'TBODY', 'TFOOT'].includes(node.tagName)) {
        group = {total: 0, complete: false};
        groups.set(node, group);
        state.group = group;
        exit.group = group;
      }
      if (mode === 'tables' && state.table && node.tagName === 'TR' && layout) {
        const row = {cells: [], group, ordinal: rowOrdinal};
        state.row = row;
        state.group = group;
        state.cell = null;
        exit.row = row;
      }
      if (mode === 'tables' && state.row && ['TD', 'TH'].includes(node.tagName) && layout) {
        const cell = {parts: [], header: node.tagName === 'TH',
          row_span: node.rowSpan, col_span: node.colSpan};
        state.row.cells.push(cell);
        state.cell = cell;
      }
      if (exit.block) append(state, '\n');
      if (node.tagName === 'BR') append(state, '\n');
      if (layout && (node instanceof HTMLImageElement || node instanceof SVGSVGElement))
        describeImage(node, state);
      stack.push(exit);
      if (node.firstChild) stack.push({node: node.firstChild, state, siblings: true, exit: false});
    }
  } catch (error) {
    if (error !== STOP) throw error;
  }

  let data;
  let source = 'document';
  if (mode === 'main' || mode === 'text') {
    const parts = mode === 'text' ? bodyText : main ? mainText : article ? articleText : bodyText;
    if (mode === 'main') source = main ? 'main' : article ? 'article' : body ? 'body' : 'none';
    data = {text: normalized(parts)};
  } else if (mode === 'links') {
    const result = [];
    for (const link of links) {
      if (!link.complete) break;
      result.push({text: normalized(link.parts), href: link.href});
    }
    data = {links: result};
  } else {
    const result = [];
    for (const table of tables) {
      const rows = [];
      for (const row of table.rows) {
        if (row.cells.some(cell => cell.row_span === 0) && !row.group?.complete) break;
        rows.push({cells: row.cells.map(cell => ({text: normalized(cell.parts), header: cell.header,
          row_span: cell.row_span || row.group.total - row.ordinal, col_span: cell.col_span}))});
      }
      if (table.complete || rows.length) result.push({rows});
    }
    data = {tables: result};
  }
  return {url, title, source, node_limit_reached: nodeLimit, data};
})
