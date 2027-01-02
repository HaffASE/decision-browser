((goal = '', inspectOnly = false, formGuards = null) => {
  // A generated-fill check must preserve the decision's original target
  // resolver and the UI observer installed just before input.
  if (!inspectOnly) globalThis.__matrixSettle?.stop();
  const MAX_NODES = 10000;
  const MAX_TEXT = 18000;
  const MAX_NAME = 4000;
  const MAX_TEXT_PROBES = 4096;
  const MAX_DEPTH = 128;
  const STOP_SCAN = Symbol('snapshot limit');
  const STOP_TEXT = Symbol('text limit');
  const controlSelector = 'a[href],button,input,textarea,select,[role],[contenteditable]';
  const roles = new Set(['button', 'option', 'tab', 'checkbox', 'radio', 'switch', 'combobox', 'menuitem']);
  const clean = value => String(value ?? '').replace(/\s+/g, ' ').trim();
  const privateControl = element => ['password', 'file', 'hidden'].includes(element.type)
    || /(?:^|\s)(?:current-password|new-password|one-time-code|cc-[\w-]+)(?:\s|$)/i.test(element.autocomplete || element.getAttribute('autocomplete') || '');
  let scanned = 0;
  let oversized = false;
  let depthTruncated = false;
  let snapshotActive = true;
  let searching = false;
  const visit = () => {
    if (snapshotActive && ++scanned > MAX_NODES) {
      if (!searching) oversized = true;
      throw STOP_SCAN;
    }
  };
  const parentInView = node => node.assignedSlot || node.parentNode
    || (node instanceof ShadowRoot && node.mode === 'open' ? node.host : null);
  const lineage = element => {
    const chain = [];
    const seen = new Set();
    for (let node = element; node && node !== document; node = parentInView(node)) {
      if (seen.has(node) || chain.length >= 128) return null;
      seen.add(node);
      if (node instanceof ShadowRoot && node.mode !== 'open') return null;
      chain.push([node, node.parentNode, node.assignedSlot || null,
        node instanceof ShadowRoot ? node.host : null]);
    }
    return chain.length && parentInView(chain.at(-1)[0]) === document ? chain : null;
  };
  const sameLineage = (left, right) => left && right && left.length === right.length
    && left.every((entry, index) => entry.every((node, field) => node === right[index][field]));
  const publicDuringScan = new WeakSet();
  const publicElement = element => {
    if (!element?.isConnected || element.ownerDocument !== document) return false;
    if (snapshotActive && publicDuringScan.has(element)) return true;
    const pending = [element];
    const seen = new Set();
    while (pending.length) {
      const ancestor = pending.pop();
      if (!ancestor || seen.has(ancestor)) continue;
      if (seen.size >= MAX_DEPTH) { depthTruncated = true; return false; }
      seen.add(ancestor);
      if (ancestor instanceof ShadowRoot) {
        if (ancestor.mode !== 'open') return false;
        pending.push(ancestor.host);
        continue;
      }
      if (!(ancestor instanceof Element)) continue;
      if (privateControl(ancestor) || ancestor.hidden || ancestor.inert
        || ancestor.getAttribute('aria-hidden') === 'true'
        || ['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE'].includes(ancestor.tagName)) return false;
      const style = getComputedStyle(ancestor);
      if (style.display === 'none' || style.visibility !== 'visible' || Number(style.opacity) === 0) return false;
      if (ancestor.tagName === 'DETAILS' && !ancestor.open) {
        const summary = Array.from(ancestor.children).find(child => child.tagName === 'SUMMARY');
        if (!summary?.contains(element)) return false;
      }
      pending.push(ancestor.parentNode, ancestor.assignedSlot);
    }
    // The observation is synchronous. Dispatch must always recheck live ancestry.
    if (snapshotActive) publicDuringScan.add(element);
    return true;
  };
  // A Range does not include nested shadow trees. Check each separately,
  // sharing a bounded structural scan between the controls and text passes.
  const deferredRoots = new WeakMap();
  let remainingProbes = 8 * MAX_NODES;
  const intersectsViewport = rect => rect.bottom > 0 && rect.top < innerHeight
    && rect.right > 0 && rect.left < innerWidth;
  const offscreenRoot = root => {
    const rect = root.host.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0 || intersectsViewport(rect)) return false;
    const pending = [root];
    const range = document.createRange();
    while (pending.length) {
      const tree = pending.pop();
      const walker = document.createTreeWalker(tree, NodeFilter.SHOW_ALL);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        if (remainingProbes <= 0) return false;
        remainingProbes--;
        // Nested slots draw their assigned nodes from an already scanned
        // parent tree. Only the outer host can import content from outside.
        if (tree === root && node instanceof HTMLSlotElement) return false;
        if (node.shadowRoot) pending.push(node.shadowRoot);
        // Range can report only the wrapper for an icon-only fixed control.
        if (node instanceof Element && (node instanceof HTMLLabelElement || node.matches(controlSelector))) {
          const box = node.getBoundingClientRect();
          if (box.width > 0 && box.height > 0 && intersectsViewport(box)) return false;
        }
      }
      range.selectNodeContents(tree);
      const content = range.getBoundingClientRect();
      if (content.width <= 0 || content.height <= 0 || intersectsViewport(content)) return false;
    }
    return true;
  };
  function* descendants(root, maximum = MAX_NODES, rejectControls = false, skipValues = false) {
    const seen = new Set([root]);
    let count = 0;
    function* walk(parent, depth) {
      if (depth > MAX_DEPTH) {
        depthTruncated = true;
        return;
      }
      let source = parent;
      let assigned;
      if (parent instanceof Element) {
        if (parent.localName === 'slot') assigned = parent.assignedNodes();
        if (parent.shadowRoot?.mode === 'open') {
          // A documentation page can contain thousands of syntax tokens per
          // embedded example. Defer offscreen components until they scroll in.
          source = parent.shadowRoot;
          if (goal && maximum === MAX_NODES) {
            if (!deferredRoots.has(source)) deferredRoots.set(source, offscreenRoot(source));
            if (deferredRoots.get(source)) {
              depthTruncated = true;
              return;
            }
          }
        }
      }
      const children = assigned?.length ? assigned : source.childNodes;
      for (let index = 0; index < children.length; index++) {
        const node = children[index];
        if (seen.has(node)) continue;
        seen.add(node);
        if (++count > maximum) throw STOP_TEXT;
        visit();
        if (node.nodeType === Node.ELEMENT_NODE) {
          if (!publicElement(node) || skipValues && ['INPUT', 'TEXTAREA', 'SELECT'].includes(node.tagName)
            || rejectControls && node !== root
            && node.matches(controlSelector)) continue;
        } else if (node.nodeType === Node.TEXT_NODE) {
          if (!publicElement(node.parentElement || node.parentNode.host)) continue;
        } else continue;
        yield node;
        if (node.nodeType === Node.ELEMENT_NODE) yield* walk(node, depth + 1);
      }
    }
    yield* walk(root, 0);
  }
  const readableText = (root, maximum = MAX_NAME + 1, excludeControls = false, requireRendered = true) => {
    if (!publicElement(root) || ['INPUT', 'TEXTAREA', 'SELECT'].includes(root.tagName)) return '';
    const parts = [];
    let length = 0;
    try {
      for (const node of descendants(root, 512, excludeControls, true)) {
        if (node.nodeType !== Node.TEXT_NODE) continue;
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
      if (searching) return '';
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
  const aliases = element => Array.from(new Set([referencedName(element), element.getAttribute('aria-label'), associatedLabel(element),
    element.getAttribute('placeholder'), element.getAttribute('name'), element.id].map(clean).filter(value => value && value.length <= 128)));
  const label = element => {
    if (!publicElement(element)) return '';
    return clean(referencedName(element) || element.getAttribute('aria-label') || associatedLabel(element)
      || element.getAttribute('placeholder')
      || (element.tagName === 'INPUT' && ['submit', 'button', 'reset'].includes(element.type) ? element.value : '')
      || readableText(element) || element.getAttribute('title') || element.name || element.id).slice(0, MAX_NAME + 1);
  };
  const role = element => (element.getAttribute('role') || '').slice(0, 256).trim().split(/\s+/).find(value => roles.has(value)) || '';
  // Navigation hints must have a public name, never a DOM id or URL fallback.
  const navigationName = element => {
    if (!publicElement(element)) return '';
    const aria = element.getAttribute('aria-label');
    if (aria && aria.length > MAX_NAME) return '';
    return referencedName(element) || clean(aria) || readableText(element, 129);
  };
  // Bind the label's checkbox and navigation panel across approval refreshes.
  const disclosure = element => {
    if (!(element instanceof HTMLLabelElement) || !element.htmlFor
      || !['true', 'false'].includes(element.getAttribute('aria-expanded'))
      || element.closest('form,a,button,[role],[contenteditable]')) return null;
    const box = element.control;
    const panel = element.getRootNode().getElementById(element.getAttribute('aria-controls') || '');
    if (!(box instanceof HTMLInputElement) || box.type !== 'checkbox' || box.form || box.name
      || box.hasAttribute('form') || box.matches(':disabled') || privateControl(box)
      || box.closest('label,form,a,button,[role],[contenteditable],[hidden],[inert],[aria-disabled="true"],[aria-hidden="true"]')
      || panel?.tagName !== 'NAV' || !navigationName(element)) return null;
    return {box, panel};
  };
  const editable = element => element.hasAttribute('contenteditable') && element.isContentEditable
    && !parentInView(element)?.isContentEditable && element.getAttribute('aria-readonly') !== 'true';
  const current = element => editable(element) ? readableText(element)
    : element.type === 'checkbox' || element.type === 'radio' ? String(element.checked) : element.value;
  const effect = element => {
    const toggle = disclosure(element);
    const form = element.form;
    const controlCount = form?.elements.length || 0;
    const controls = Array.from({length: Math.min(controlCount, 257)}, (_, index) => form.elements[index]);
    const submitter = form && ['INPUT', 'TEXTAREA'].includes(element.tagName) && !['submit', 'image', 'button'].includes(element.type)
      ? controls.find(control => !control.disabled && ['submit', 'image'].includes(control.type)) : null;
    const owner = submitter || element;
    const destination = form ? [owner.hasAttribute('formaction') ? owner.formAction : form.action,
      owner.hasAttribute('formmethod') ? owner.formMethod : form.method,
      owner.hasAttribute('formtarget') ? owner.formTarget : form.target] : null;
    const signals = [label(element), element.id, element.name, toggle?.box.id, toggle?.panel.id,
      form?.id, form?.name, submitter && label(submitter), submitter?.id, submitter?.name]
      .filter(Boolean).map(value => clean(value).slice(0, MAX_NAME));
    const formState = controls.slice(0, 256).map(control => [
      control.tagName, control.type, control.name, !!control.disabled,
      privateControl(control) && control.type !== 'hidden' ? null : String(control.value ?? '').slice(0, MAX_NAME + 1),
      !!control.checked,
      control.tagName === 'SELECT' ? Array.from(control.options).slice(0, 256).map(option => [option.value, !!option.selected, !!option.disabled]) : null
    ]);
    return {
      ...(toggle && {navigationToggle: {checkbox: elementId(toggle.box),
        panel: elementId(toggle.panel), checked: toggle.box.checked}}),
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
  const targets = new Map();
  const descriptorByElement = new WeakMap();
  const nativeFormOwner = element => element.matches('button,input,textarea,select')
    && element.form instanceof HTMLFormElement ? element.form : null;
  const validTarget = descriptor => descriptor?.document === document
    && descriptor.element.isConnected && publicElement(descriptor.element)
    && (!descriptor.toggle || (descriptor.toggle.box === descriptor.element.control
      && descriptor.toggle.panel === disclosure(descriptor.element)?.panel))
    && descriptor.formOwner === nativeFormOwner(descriptor.element)
    && sameLineage(descriptor.chain, lineage(descriptor.element));
  const target = id => {
    const descriptor = targets.get(id);
    return validTarget(descriptor) ? descriptor.element : null;
  };
  const hitTarget = (element, x, y) => {
    let hit = document.elementFromPoint(x, y);
    const roots = new Set();
    while (hit?.shadowRoot?.mode === 'open') {
      if (roots.has(hit.shadowRoot) || roots.size >= MAX_DEPTH) return false;
      roots.add(hit.shadowRoot);
      const nested = hit.shadowRoot.elementFromPoint(x, y);
      if (!nested || nested === hit) break;
      hit = nested;
    }
    const seen = new Set();
    for (let node = hit; node && seen.size < MAX_DEPTH; node = parentInView(node)) {
      if (node === element) return true;
      if (seen.has(node)) return false;
      seen.add(node);
      if (node instanceof Element && (node.matches('a[href],button,input,textarea,select')
        || role(node) || editable(node))) return false;
    }
    return false;
  };
  const hasFocus = element => {
    const descriptor = descriptorByElement.get(element);
    if (!element || descriptor && !validTarget(descriptor)) return false;
    let active = document.activeElement;
    const seen = new Set();
    while (active?.shadowRoot?.mode === 'open' && active.shadowRoot.activeElement) {
      if (seen.has(active) || seen.size >= MAX_DEPTH) return false;
      seen.add(active);
      active = active.shadowRoot.activeElement;
    }
    return active === element;
  };
  // A loading layer can cover a whole list while its text is already painted.
  // Signal a possible re-read only. Never expose or dispatch a covered target.
  const blockers = new WeakSet();
  let coveredLinks = false;
  const geometry = element => {
    const descriptor = descriptorByElement.get(element);
    if (!publicElement(element) || descriptor && !validTarget(descriptor)
      || element.disabled || element.matches(':disabled')) return null;
    const ancestors = new Set();
    for (let ancestor = element; ancestor; ancestor = parentInView(ancestor)) {
      if (ancestors.has(ancestor) || ancestors.size >= MAX_DEPTH) return null;
      ancestors.add(ancestor);
      if (ancestor instanceof Element && ancestor.getAttribute('aria-disabled') === 'true') return null;
    }
    const bounds = element.getBoundingClientRect();
    const x = bounds.x + bounds.width / 2;
    const y = bounds.y + bounds.height / 2;
    if (bounds.width <= 0 || bounds.height <= 0 || x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) return null;
    if (!hitTarget(element, x, y)) {
      if (snapshotActive && !inspectOnly && !coveredLinks && element instanceof HTMLAnchorElement
        && element.hasAttribute('href') && element.origin === location.origin) {
        const blocker = document.elementFromPoint(x, y);
        if (blocker && !blocker.contains(element) && !element.contains(blocker)) {
          coveredLinks = blockers.has(blocker);
          blockers.add(blocker);
        }
      }
      return null;
    }
    return {x, y, label: label(element), value: editable(element) ? current(element) : element.value, current: current(element),
      tag: element.tagName, type: element.type || '', effect: effect(element), editable: editable(element), role: role(element)};
  };
  const optionLabel = option => {
    const label = option.getAttribute('label');
    if (!label) return readableText(option, MAX_NAME + 1, false, false);
    if (!publicElement(option)) return '';
    if (label.length > MAX_NAME) {
      if (snapshotActive) oversized = true;
      return label.slice(0, MAX_NAME + 1);
    }
    return clean(label);
  };
  const selectOptions = element => element instanceof HTMLSelectElement && element.options.length <= 255
    ? Array.from(element.options, option => ({value: option.value,
      label: optionLabel(option), disabled: option.matches(':disabled')}))
    : null;
  if (!inspectOnly) {
    globalThis.__matrixControlGeometry = geometry;
    globalThis.__matrixSelectOptions = selectOptions;
    globalThis.__matrixTarget = target;
    globalThis.__matrixHasFocus = hasFocus;
    if (formGuards) formGuards.publicLabel = (element, expected) => {
      if (!expected || !publicElement(element)) return false;
      const name = referencedName(element) || element.getAttribute('aria-label') || associatedLabel(element)
        || element.getAttribute('placeholder');
      return !!name && clean(name) === expected;
    };
    delete globalThis.__matrixNodes;
  }
  globalThis.__matrixIds ??= new WeakMap();
  globalThis.__matrixNextId ??= 0;
  const elementId = element => {
    if (!globalThis.__matrixIds.has(element)) globalThis.__matrixIds.set(element, `e${++globalThis.__matrixNextId}`);
    return globalThis.__matrixIds.get(element);
  };
  globalThis.__matrixFormIds ??= new WeakMap();
  globalThis.__matrixNextFormId ??= 0;
  const choices = [];
  const distant = [];
  const distantLink = element => {
    if (!element.hasAttribute('href') || element.hasAttribute('download')
      || (element.target && element.target.toLowerCase() !== '_self')
      || element.protocol !== location.protocol || element.origin !== location.origin
      || element.username || element.password || element.href === location.href
      || element.closest('form,[contenteditable],[aria-disabled="true"]')) return false;
    const rect = element.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0 && !intersectsViewport(rect);
  };
  // Advisory only. Reuse the bounded public traversal rather than scanning the DOM again.
  const busyIndicator = '[aria-busy="true" i],progress:not([value]),[role="progressbar"]:not([aria-valuenow])';
  let loading = document.readyState !== 'complete' || document.documentElement.matches(busyIndicator);
  const formOwners = new Map();
  let snapshotSize = 0;
  try {
    for (const element of descendants(document.documentElement)) {
      if (!(element instanceof Element)) continue;
      if (!loading && !inspectOnly && element.matches(busyIndicator)) loading = true;
      const toggle = goal && disclosure(element);
      if (!toggle && !element.matches(controlSelector)) continue;
      if (oversized) break;
      const isEditable = editable(element);
      const native = element.matches('a[href],button,input,textarea,select');
      if (!native && !isEditable && !role(element) && !toggle) continue;
      const state = geometry(element);
      if (!state) {
        // Both discovery and the separate label scan are bounded by MAX_NODES.
        // Unrelated links near the top must not crowd out a later goal match.
        if (goal && element instanceof HTMLAnchorElement && distantLink(element)) distant.push(element);
        continue;
      }
      const id = elementId(element);
      const chain = lineage(element);
      if (!chain) continue;
      const owner = nativeFormOwner(element);
      const descriptor = {element, document, chain, formOwner: owner, toggle};
      targets.set(id, descriptor);
      descriptorByElement.set(element, descriptor);
      const nativeEditable = ((element.tagName === 'INPUT' && !['button', 'submit', 'checkbox', 'radio', 'range', 'file'].includes(element.type))
        || element.tagName === 'TEXTAREA') && !element.readOnly;
      const operation = element.tagName === 'SELECT' ? 'select' : nativeEditable || isEditable ? 'fill' : 'click';
      if (state.label.length > MAX_NAME) { oversized = true; break; }
      const choice = {id, operation, label: state.label,
        aliases: aliases(element),
        editable: isEditable, role: state.role};
      if (owner) {
        if (!formOwners.has(owner)) formOwners.set(owner, formOwners.size + 1);
        choice.formOwner = formOwners.get(owner);
        let formId = globalThis.__matrixFormIds.get(owner);
        if (!formId) { formId = ++globalThis.__matrixNextFormId; globalThis.__matrixFormIds.set(owner, formId); }
        choice.nativeFormId = formId;
        if (operation === 'click' && ['BUTTON', 'INPUT'].includes(element.tagName)
          && ['submit', 'image'].includes(element.type) && !owner.hasAttribute('novalidate')
          && !element.formNoValidate) choice.validatingSubmit = true;
        if ((operation === 'fill' || operation === 'select') && element.willValidate
          && !element.validity.valid) choice.nativeInvalid = true;
        if (operation === 'fill' && element.willValidate && element.validity.valueMissing)
          choice.missingRequiredValue = true;
      }
      if (['INPUT', 'TEXTAREA', 'SELECT'].includes(element.tagName) || isEditable) {
        choice.current = state.current;
        if (choice.current.length > MAX_NAME) { oversized = true; break; }
      }
      if (element.tagName === 'SELECT') {
        if (element.options.length > 255) { oversized = true; break; }
        if (element.multiple) choice.multiple = true;
        choice.options = selectOptions(element);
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
    if (error !== STOP_SCAN && error !== STOP_TEXT) throw error;
    oversized = true;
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
  // The text pass revisits the same tree. Bound it independently and keep
  // the hard control-discovery limit for genuinely oversized documents.
  if (goal) scanned = 0;
  try {
    for (const textNode of descendants(document.body || document.documentElement, MAX_NODES, false, true)) {
      if (textNode.nodeType !== Node.TEXT_NODE) continue;
      if (oversized || textLength >= MAX_TEXT || textProbes >= MAX_TEXT_PROBES) { textTruncated = true; break; }
      if (textNode.length > 262144) { textTruncated = true; continue; }
      if (!textNode.data.trim()) continue;
      const parts = [];
      viewportText(textNode, 0, textNode.length, parts);
      textParts.push(parts.join(''));
      textLength++;
    }
  } catch (error) {
    if (error !== STOP_SCAN && error !== STOP_TEXT) throw error;
    textTruncated = true;
  }
  // Keep unseen page data local to this isolated world. The provider can
  // request a scroll only for a rendered link explicitly named in the goal.
  const matches = new Map();
  const matchText = text => text.normalize('NFC').toLowerCase().normalize('NFC');
  const linkKey = (href, name) => JSON.stringify([href, matchText(name)]);
  const visible = new Set();
  if (distant.length) {
    for (const choice of choices) {
      if (choice.href) visible.add(linkKey(choice.href, choice.label));
    }
  }
  const query = matchText(clean(goal));
  const namedInGoal = label => {
    const needle = matchText(label);
    for (let at = query.indexOf(needle); at !== -1; at = query.indexOf(needle, at + 1)) {
      // Include both UTF-16 units of a possible adjacent non-BMP character.
      const end = at + needle.length;
      if (!/[\p{L}\p{N}\p{M}\p{Pc}]$/u.test(query.slice(Math.max(0, at - 2), at))
        && !/^[\p{L}\p{N}\p{M}\p{Pc}]/u.test(query.slice(end, end + 2))) return true;
    }
    return false;
  };
  searching = true;
  scanned = 0;
  try {
    for (const element of distant) {
      const name = navigationName(element);
      if (!name || name.length > 128 || !namedInGoal(name)) continue;
      const key = linkKey(element.href, name);
      if (visible.has(key) || matches.has(key)) continue;
      const chain = lineage(element);
      if (chain) matches.set(key, {element, document, chain, formOwner: null, href: element.href, name});
    }
  } catch (error) {
    if (error !== STOP_SCAN) throw error;
  }
  searching = false;
  snapshotActive = false;
  const links = [...matches.values()].sort((a, b) => b.name.length - a.name.length).slice(0, 4);
  const sourceUrl = location.href;
  const reveals = new Map();
  for (const link of links) {
    const id = `scroll-${elementId(link.element)}`;
    const choice = {id, operation: 'scroll', label: link.name};
    snapshotSize += JSON.stringify(choice).length;
    if (choices.length >= 4096 || snapshotSize > 1000000) break;
    reveals.set(id, link);
    choices.push(choice);
  }
  if (!inspectOnly) {
    globalThis.__matrixReveal = id => {
      const link = reveals.get(id);
      if (location.href !== sourceUrl || !validTarget(link) || link.element.href !== link.href
        || !distantLink(link.element) || navigationName(link.element) !== link.name) return false;
      link.element.scrollIntoView({block: 'center', inline: 'nearest', behavior: 'instant'});
      return true;
    };
  }
  return {url: location.href, text: textParts.map(clean).filter(Boolean).join('\n').slice(0, MAX_TEXT),
    ...(!inspectOnly && loading ? {loading: true} : {}),
    ...(loading && coveredLinks && !oversized ? {coveredLinks: true} : {}),
    textTruncated, depthTruncated, choices, oversized,
    scroll: {x: scrollX, y: scrollY, up: scrollY > 0, down: scrollY + innerHeight < document.documentElement.scrollHeight}};
})
