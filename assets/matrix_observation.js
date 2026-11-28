(() => {
  globalThis.__matrixSettle?.stop();
  const MAX_NODES = 10000;
  const MAX_TEXT = 18000;
  const MAX_NAME = 4000;
  const MAX_TEXT_PROBES = 4096;
  const STOP_SCAN = Symbol('snapshot limit');
  const STOP_TEXT = Symbol('text limit');
  const controlSelector = 'a[href],button,input,textarea,select,[role],[contenteditable]';
  const roles = new Set(['button', 'option', 'tab', 'checkbox', 'radio', 'switch', 'combobox', 'menuitem']);
  const clean = value => String(value ?? '').replace(/\s+/g, ' ').trim();
  const privateControl = element => ['password', 'file', 'hidden'].includes(element.type)
    || /(?:^|\s)(?:current-password|new-password|one-time-code|cc-[\w-]+)(?:\s|$)/i.test(element.autocomplete || element.getAttribute('autocomplete') || '');
  let scanned = 0;
  let oversized = false;
  let snapshotActive = true;
  const visit = () => {
    if (snapshotActive && ++scanned > MAX_NODES) {
      oversized = true;
      throw STOP_SCAN;
    }
  };
  const publicElement = element => {
    if (!element?.isConnected || element.ownerDocument !== document) return false;
    let depth = 0;
    for (let ancestor = element; ancestor; ancestor = ancestor.parentElement) {
      if (++depth > 128 || privateControl(ancestor) || ancestor.hidden || ancestor.inert
        || ancestor.getAttribute('aria-hidden') === 'true'
        || ['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE'].includes(ancestor.tagName)) return false;
      const style = getComputedStyle(ancestor);
      if (style.display === 'none' || style.visibility !== 'visible' || Number(style.opacity) === 0) return false;
      if (ancestor.tagName === 'DETAILS' && !ancestor.open) {
        const summary = Array.from(ancestor.children).find(child => child.tagName === 'SUMMARY');
        if (!summary?.contains(element)) return false;
      }
    }
    return true;
  };
  const readableText = (root, maximum = MAX_NAME + 1, excludeControls = false, requireRendered = true) => {
    if (!publicElement(root)) return '';
    const parts = [];
    let length = 0;
    let nodes = 0;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        if (++nodes > 512) throw STOP_TEXT;
        visit();
        if (node.nodeType === Node.ELEMENT_NODE) {
          if (!publicElement(node) || ['INPUT', 'TEXTAREA', 'SELECT'].includes(node.tagName)
            || excludeControls && node !== root && node.matches(controlSelector)) return NodeFilter.FILTER_REJECT;
          return NodeFilter.FILTER_SKIP;
        }
        return publicElement(node.parentElement) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
      }
    });
    let node;
    try {
      while ((node = walker.nextNode())) {
        const text = node.data.slice(0, maximum - length);
        if (!text.trim()) continue;
        const range = document.createRange();
        range.setStart(node, 0);
        range.setEnd(node, text.length);
        if (requireRendered && !Array.from(range.getClientRects()).some(rect => rect.width > 0 && rect.height > 0)) continue;
        parts.push(text.slice(0, maximum - length));
        length += text.length;
        if (length >= maximum) break;
      }
    } catch (error) {
      if (error !== STOP_TEXT) throw error;
      if (snapshotActive) oversized = true;
    }
    return clean(parts.join('')).slice(0, maximum);
  };
  const referencedName = (element, seen = new Set(), depth = 0) => {
    if (depth >= 8 || seen.size >= 32 || seen.has(element) || !publicElement(element)) return '';
    seen.add(element);
    const root = element.getRootNode();
    const ids = (element.getAttribute('aria-labelledby') || '').slice(0, 4096).trim().split(/\s+/).slice(0, 32);
    const parts = [];
    for (const id of ids) {
      if (!id || seen.size >= 32) break;
      const reference = root.getElementById?.(id);
      if (!reference || seen.has(reference) || !publicElement(reference)) continue;
      const nested = referencedName(reference, seen, depth + 1);
      parts.push(nested || clean(reference.getAttribute('aria-label')) || readableText(reference));
    }
    return clean(parts.join(' ')).slice(0, MAX_NAME + 1);
  };
  const associatedLabel = element => element.labels
    ? clean(Array.from(element.labels).slice(0, 32).map(label => readableText(label, MAX_NAME + 1, true)).join(' ')).slice(0, MAX_NAME + 1)
    : '';
  const label = element => {
    if (!publicElement(element)) return '';
    return clean(referencedName(element) || element.getAttribute('aria-label') || associatedLabel(element)
      || element.getAttribute('placeholder')
      || (element.tagName === 'INPUT' && ['submit', 'button', 'reset'].includes(element.type) ? element.value : '')
      || readableText(element) || element.getAttribute('title') || element.name || element.id).slice(0, MAX_NAME + 1);
  };
  const role = element => (element.getAttribute('role') || '').slice(0, 256).trim().split(/\s+/).find(value => roles.has(value)) || '';
  const editable = element => element.hasAttribute('contenteditable') && element.isContentEditable
    && !element.parentElement?.isContentEditable && element.getAttribute('aria-readonly') !== 'true';
  const current = element => editable(element) ? readableText(element)
    : element.type === 'checkbox' || element.type === 'radio' ? String(element.checked) : element.value;
  const effect = element => {
    const form = element.form;
    const controlCount = form?.elements.length || 0;
    const controls = Array.from({length: Math.min(controlCount, 257)}, (_, index) => form.elements[index]);
    const submitter = form && ['INPUT', 'TEXTAREA'].includes(element.tagName) && !['submit', 'image', 'button'].includes(element.type)
      ? controls.find(control => !control.disabled && ['submit', 'image'].includes(control.type)) : null;
    const owner = submitter || element;
    const destination = form ? [owner.hasAttribute('formaction') ? owner.formAction : form.action,
      owner.hasAttribute('formmethod') ? owner.formMethod : form.method,
      owner.hasAttribute('formtarget') ? owner.formTarget : form.target] : null;
    const signals = [label(element), element.id, element.name, form?.id, form?.name, submitter && label(submitter), submitter?.id, submitter?.name]
      .filter(Boolean).map(value => clean(value).slice(0, MAX_NAME));
    const formState = controls.slice(0, 256).map(control => [
      control.tagName, control.type, control.name, !!control.disabled,
      privateControl(control) && control.type !== 'hidden' ? null : String(control.value ?? '').slice(0, MAX_NAME + 1),
      !!control.checked,
      control.tagName === 'SELECT' ? Array.from(control.options).slice(0, 256).map(option => [option.value, !!option.selected, !!option.disabled]) : null
    ]);
    return {
      href: element.tagName === 'A' ? element.href : null,
      destination,
      linkTarget: element.tagName === 'A' ? element.target : null,
      formContext: readableText(form, 2000, true),
      signals,
      formState,
      oversized: controlCount > 256 || formState.some(state => typeof state[4] === 'string' && state[4].length > MAX_NAME),
      sensitiveForm: !!form && controls.some(control => !control.disabled && control.type !== 'hidden' && privateControl(control)),
      download: element.hasAttribute('download'),
      submitter: submitter ? [submitter.tagName, submitter.type, label(submitter), submitter.id, submitter.name] : null,
      ariaState: Object.fromEntries([
        ['role', role(element)],
        ...['checked', 'selected', 'expanded', 'pressed', 'disabled', 'readonly']
          .map(name => [name, element.getAttribute(`aria-${name}`)?.slice(0, 128) ?? null]),
        ['editable', editable(element)]
      ])
    };
  };
  const geometry = element => {
    if (!publicElement(element) || element.disabled || element.matches(':disabled')
      || element.closest('[aria-disabled="true"]')) return null;
    const bounds = element.getBoundingClientRect();
    const x = bounds.x + bounds.width / 2;
    const y = bounds.y + bounds.height / 2;
    if (bounds.width <= 0 || bounds.height <= 0 || x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) return null;
    const hit = document.elementFromPoint(x, y);
    if (hit !== element && !element.contains(hit)) return null;
    return {x, y, label: label(element), value: editable(element) ? current(element) : element.value, current: current(element),
      tag: element.tagName, type: element.type || '', effect: effect(element), editable: editable(element), role: role(element)};
  };
  globalThis.__matrixControlGeometry = geometry;
  globalThis.__matrixNodes ??= new Map();
  globalThis.__matrixIds ??= new WeakMap();
  globalThis.__matrixNextId ??= 0;
  const choices = [];
  let snapshotSize = 0;
  const walker = document.createTreeWalker(document.documentElement, NodeFilter.SHOW_ELEMENT, {
    acceptNode(element) {
      visit();
      if (!publicElement(element)) return NodeFilter.FILTER_REJECT;
      return element.matches(controlSelector) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
    }
  });
  let element;
  try {
    while ((element = walker.nextNode())) {
      if (oversized) break;
      const isEditable = editable(element);
      const native = element.matches('a[href],button,input,textarea,select');
      if (!native && !isEditable && !role(element)) continue;
      const state = geometry(element);
      if (!state) continue;
      let id = globalThis.__matrixIds.get(element);
      if (!id) { id = `e${++globalThis.__matrixNextId}`; globalThis.__matrixIds.set(element, id); }
      globalThis.__matrixNodes.set(id, element);
      const nativeEditable = ((element.tagName === 'INPUT' && !['button', 'submit', 'checkbox', 'radio', 'range', 'file'].includes(element.type))
        || element.tagName === 'TEXTAREA') && !element.readOnly;
      const operation = element.tagName === 'SELECT' ? 'select' : nativeEditable || isEditable ? 'fill' : 'click';
      if (state.label.length > MAX_NAME) { oversized = true; break; }
      const choice = {id, operation, label: state.label,
        aliases: Array.from(new Set([referencedName(element), element.getAttribute('aria-label'), associatedLabel(element),
          element.getAttribute('placeholder'), element.getAttribute('name'), element.id].map(clean).filter(value => value && value.length <= 128))),
        editable: isEditable, role: state.role};
      if (['INPUT', 'TEXTAREA', 'SELECT'].includes(element.tagName) || isEditable) {
        choice.current = state.current;
        if (choice.current.length > MAX_NAME) { oversized = true; break; }
      }
      if (element.tagName === 'SELECT') {
        if (element.options.length > 255) { oversized = true; break; }
        choice.options = Array.from(element.options, option => ({value: option.value, label: readableText(option, MAX_NAME + 1, false, false), disabled: option.disabled}));
      }
      if (element.tagName === 'A') choice.href = element.href;
      choice.effect = state.effect;
      if (choice.effect.oversized) { oversized = true; break; }
      choice.context = state.effect.formContext;
      choice.inputType = state.type;
      choice.tag = state.tag;
      snapshotSize += JSON.stringify(choice).length;
      if (choices.length >= 4096 || snapshotSize > 1000000 || oversized) { oversized = true; break; }
      choices.push(choice);
    }
  } catch (error) {
    if (error !== STOP_SCAN) throw error;
  }
  let textTruncated = false;
  let textProbes = 0;
  let textLength = 0;
  const textParts = [];
  const intersects = rect => rect.width > 0 && rect.height > 0 && rect.bottom > 0 && rect.top < innerHeight
    && rect.right > 0 && rect.left < innerWidth;
  const viewportText = (node, start, end, parts) => {
    if (start >= end) return;
    if (++textProbes > MAX_TEXT_PROBES || textLength >= MAX_TEXT) { textTruncated = true; return; }
    const range = document.createRange();
    range.setStart(node, start);
    range.setEnd(node, end);
    const rects = Array.from(range.getClientRects());
    if (!rects.some(intersects)) return;
    const oneCharacter = end - start === 1 || end - start === 2
      && /[\uD800-\uDBFF]/.test(node.data[start]) && /[\uDC00-\uDFFF]/.test(node.data[start + 1]);
    if (oneCharacter || rects.every(rect => rect.top >= 0 && rect.bottom <= innerHeight && rect.left >= 0 && rect.right <= innerWidth)) {
      const part = node.data.slice(start, end);
      parts.push(part.slice(0, MAX_TEXT - textLength));
      textLength += part.length;
      if (textLength > MAX_TEXT) textTruncated = true;
      return;
    }
    let middle = start + Math.floor((end - start) / 2);
    if (middle < end - 1 && /[\uD800-\uDBFF]/.test(node.data[middle - 1]) && /[\uDC00-\uDFFF]/.test(node.data[middle])) middle++;
    viewportText(node, start, middle, parts);
    viewportText(node, middle, end, parts);
  };
  const texts = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      visit();
      if (node.nodeType === Node.ELEMENT_NODE) {
        return publicElement(node) && !['INPUT', 'TEXTAREA', 'SELECT'].includes(node.tagName)
          ? NodeFilter.FILTER_SKIP : NodeFilter.FILTER_REJECT;
      }
      return publicElement(node.parentElement) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
    }
  });
  let textNode;
  try {
    while ((textNode = texts.nextNode())) {
      if (oversized || textLength >= MAX_TEXT || textProbes >= MAX_TEXT_PROBES) { textTruncated = true; break; }
      if (textNode.length > 262144) { textTruncated = true; continue; }
      if (!textNode.data.trim()) continue;
      const parts = [];
      viewportText(textNode, 0, textNode.length, parts);
      textParts.push(parts.join(''));
      textLength++;
    }
  } catch (error) {
    if (error !== STOP_SCAN) throw error;
    textTruncated = true;
  }
  snapshotActive = false;
  return {url: location.href, text: textParts.map(clean).filter(Boolean).join('\n').slice(0, MAX_TEXT),
    textTruncated, choices, oversized,
    scroll: {up: scrollY > 0, down: scrollY + innerHeight < document.documentElement.scrollHeight}};
})()
