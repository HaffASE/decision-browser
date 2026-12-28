// This runs in the isolated observation world, in the same turn as the snapshot.
// Keep private bindings here. No additional form data crosses the CDP boundary.
((snapshot, {publicLabel, inspect}) => {
  const resolve = globalThis.__matrixTarget;
  const geometry = globalThis.__matrixControlGeometry;
  const options = globalThis.__matrixSelectOptions;
  const baseTarget = () => document.querySelector('base[target]')?.getAttribute('target');
  const originalBaseTarget = baseTarget();
  const originalBaseURI = document.baseURI;
  const forms = new Map();
  const byId = new Map();
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  const lineage = element => {
    const result = [];
    for (let node = element; node && node !== document; node = node.assignedSlot || node.parentNode || node.host) {
      if (result.length >= 128) return null;
      result.push([node, node.parentNode, node.assignedSlot]);
    }
    return result;
  };
  const bind = node => {
    const path = lineage(node);
    const names = ['id','name','type','form','formaction','formmethod','formtarget','formenctype',
      'formnovalidate','action','method','target','enctype','novalidate','autocomplete','readonly',
      'disabled','required','min','max','step','pattern','minlength','maxlength','multiple',
      'dirname','dir','placeholder','aria-label','aria-labelledby','aria-required','aria-disabled','hidden','inert'];
    // A dirname contributes another name/value pair, including inherited or
    // automatic directionality. Check HTML direction, not just the local dir.
    const attributes = () => names.map(name => node.getAttribute(name)).concat(
      node.hasAttribute('dirname') ? node.matches(':dir(rtl)') : null
    );
    const initial = attributes();
    const indeterminate = node.indeterminate;
    const disabled = node.matches(':disabled');
    if (!path || initial.some(s => s && s.length > 4000)) return null;
    return () => node.isConnected && node.matches(':disabled') === disabled && node.indeterminate === indeterminate && path.every(([element, parent, slot]) =>
      element.parentNode === parent && element.assignedSlot === slot) && same(attributes(), initial);
  };
  // formState carries selectedness, value and the option's own disabled bit.
  // Even a hidden select can submit a different payload after an optgroup
  // change. Keep node identities and the remaining semantics in this world.
  let optionBudget = 4096;
  let optionTextBudget = 1000000;
  const bindOptions = select => {
    if ((optionBudget -= select.options.length) < 0) return null;
    const entries = [];
    for (const option of select.options) {
      const path = lineage(option);
      const group = option.closest('optgroup');
      const content = () => [option.label, option.text, group?.label ?? ''];
      const initial = content();
      const disabled = option.matches(':disabled');
      if (!path || initial.some(text => text.length > 4000 || (optionTextBudget -= text.length) < 0)) return null;
      entries.push(index => select.options[index] === option
        && path.every(([element, parent, slot]) => element.parentNode === parent && element.assignedSlot === slot)
        && option.matches(':disabled') === disabled && same(content(), initial));
    }
    return () => select.options.length === entries.length && entries.every((check, i) => check(i));
  };
  // HTMLFormElement.elements excludes image submitters. Include them separately
  // when identifying the default button for Enter.
  const images = owner => Array.from(owner.getRootNode().querySelectorAll('input[type="image"]'))
    .filter(image => image.form === owner);
  const makeForm = (owner, choice) => {
    if (!(owner.elements instanceof HTMLFormControlsCollection) || owner.elements.length > 256
        || choice.effect.sensitiveForm || choice.effect.oversized || snapshot.oversized) return null;
    const controls = Array.from(owner.elements);
    const state = choice.effect.formState;
    const unsupported = element => !element.matches('input,button,textarea,select')
      || element.form !== owner || (element.tagName === 'SELECT' && element.options.length > 255);
    if (controls.length !== state.length || controls.some(unsupported) || state.some(row => row[4] === null)) return null;
    const imageButtons = images(owner);
    if (imageButtons.length > 256) return null;
    const elements = [owner, ...controls, ...imageButtons];
    const bindings = elements.map(bind);
    for (const element of controls) {
      if (element.tagName === 'SELECT') bindings.push(bindOptions(element));
    }
    if (bindings.includes(null)) return null;
    const invalid = controls.map(element => element.willValidate && !element.validity.valid);
    const visible = new Map();
    const check = changes => {
      if (location.href !== snapshot.url || document.baseURI !== originalBaseURI || baseTarget() !== originalBaseTarget
          || !bindings.every(validate => validate())
          || owner.elements.length !== controls.length
          || controls.some((element, index) => owner.elements[index] !== element || unsupported(element))) return false;
      const liveImages = images(owner);
      if (liveImages.length !== imageButtons.length || liveImages.some((e,i) => e !== imageButtons[i])) return false;
      const expected = structuredClone(state);
      const validity = invalid.slice();
      for (const {element, operation, value} of changes) {
        const at = controls.indexOf(element);
        if (at < 0) return false;
        if (operation === 'click') expected[at][5] = !expected[at][5];
        else {
          expected[at][4] = value;
          if (operation === 'select') {
            for (const option of expected[at][6]) option[1] = option[0] === value;
          }
        }
        validity[at] = false;
      }
      if (controls.some((element,i) => (element.willValidate && !element.validity.valid) !== validity[i])) return false;
      for (const [id, {element, choice}] of visible) {
        if (resolve(id) !== element || globalThis.__matrixTarget(id) !== element) return false;
        const live = geometry(element);
        if (!live || live.label !== choice.label || live.type !== choice.inputType
            || live.role !== choice.role || live.editable !== choice.editable
            || !same(live.effect, {...choice.effect, formState:expected})
            || (choice.options && !same(choice.options, options(element)))) return false;
      }
      return true;
    };
    return {owner, controls, imageButtons, visible, check};
  };
  for (const choice of snapshot.choices) {
    // Image inputs are native submit buttons, never editable text targets.
    if (choice.tag === 'INPUT' && choice.inputType === 'image') choice.operation = 'click';
    if (!choice.nativeFormId) continue;
    const element = resolve(choice.id);
    if (!element?.form) continue;
    const owner = element.form;
    if (!forms.has(owner)) forms.set(owner, makeForm(owner, choice));
    const form = forms.get(owner);
    if (!form) continue;
    form.visible.set(choice.id, {element, choice});
    byId.set(choice.id, form);
  }
  const submitButton = element => {
    if (!element?.form || !['submit','image'].includes(element.type)
        || element.matches(':disabled') || !element.matches('button,input')) return false;
    // An explicitly empty formtarget overrides the form attribute. An empty
    // effective target still inherits the document's first base target.
    const explicit = element.getAttribute('formtarget') ?? element.form.getAttribute('target');
    const target = explicit || baseTarget();
    return !target || target.toLowerCase() === '_self';
  };
  const enterTargets = [];
  const submitTargets = [];
  const defaultButtons = new Map();
  for (const [id, form] of byId) {
    const element = form.visible.get(id).element;
    if (submitButton(element)) submitTargets.push(id);
    const buttons = form.controls.filter(e => e.type === 'submit');
    if (element.tagName === 'INPUT' && ['text','search','email','url','tel','number'].includes(element.type)
        && !form.imageButtons.length && buttons.length === 1 && submitButton(buttons[0])
        && [...form.visible.values()].some(item => item.element === buttons[0])) {
      enterTargets.push(id);
      defaultButtons.set(id, buttons[0]);
    }
  }
  globalThis.__matrixBindSubmission = (id, entering) => {
    const form = byId.get(id);
    if (!form) return false;
    const element = form.visible.get(id).element;
    const submitter = entering ? defaultButtons.get(id) : element;
    if (!submitButton(submitter) || !form.check([])) return false;
    globalThis.__matrixSubmission = {id, entering, submitter, check: () =>
      submitter.form === form.owner && submitButton(submitter) && form.check([])};
    return true;
  };
  const eligible = ({element, choice}) => {
    if (element.matches(':disabled') || element.readOnly || element.indeterminate) return false;
    switch (choice.operation) {
      case 'fill':
        return (element.tagName === 'TEXTAREA' || (element.tagName === 'INPUT'
          && ['text','email','tel','search','url'].includes(element.type)))
          && element.willValidate && element.validity.valueMissing && !element.value;
      case 'click': return element.tagName === 'INPUT' && element.type === 'checkbox';
      case 'select': return element.tagName === 'SELECT' && !element.multiple;
      default: return false;
    }
  };
  // Never attach the probe to the page or dispatch validation events. Scripted
  // values do not set tooLong/tooShort, so enforce both UTF-16 limits explicitly.
  const accepts = (element, value) => {
    if (!value || element.validity.customError
        || (element.maxLength >= 0 && value.length > element.maxLength)
        || value.length < element.minLength) return false;
    const probe = document.implementation.createHTMLDocument('').createElement(element.localName);
    for (const name of ['type', 'required', 'multiple', 'pattern', 'minlength', 'maxlength']) {
      if (element.hasAttribute(name)) probe.setAttribute(name, element.getAttribute(name));
    }
    probe.value = value;
    return probe.value === value && probe.willValidate && probe.validity.valid;
  };
  globalThis.__matrixBindBatch = (targets, submit, values) => {
    const form = byId.get(submit);
    if (!form || !submitButton(form.visible.get(submit).element) || form.imageButtons.length
        || form.controls.some(e => e.type === 'checkbox' && e.indeterminate)
        || !form.visible.get(submit).choice.validatingSubmit || form.controls.filter(e => e.type === 'submit').length !== 1
        || targets.some(id => byId.get(id) !== form || !eligible(form.visible.get(id))) || new Set(targets).size !== targets.length
        || targets.length < 2 || targets.length > 5 || values.length !== targets.length) return false;
    // Uniqueness was proved across the full observation. Recheck the same
    // names by stable ID, including competitors outside this form.
    const names = new Map(snapshot.choices.map(c => [c.id, [c.label, c.aliases]]));
    const namesMatch = () => {
      const live = inspect();
      return !live.oversized && !live.depthTruncated && !live.textTruncated && live.choices.length === names.size
        && live.choices.every(c => same(names.get(c.id), [c.label, c.aliases]));
    };
    const check = changes => form.check(changes) && namesMatch() && targets.every((id, i) => {
      const {element, choice} = form.visible.get(id);
      if (!publicLabel(element, choice.label)) return false;
      if (choice.operation === 'fill') return accepts(element, values[i]);
      // form.check already requires the completed prefix to be valid. Only
      // pending checkboxes should be evaluated in their toggled state.
      if (i < changes.length) return true;
      if (!element.willValidate || element.validity.customError) return false;
      if (choice.operation === 'click') return !element.required || !element.checked;
      return !!values[i] && choice.options.filter(o => o.value === values[i] && !o.disabled).length === 1;
    });
    if (!check([])) return false;
    const changes = [];
    let observed = 0;
    globalThis.__matrixBatch = {
      current: index => changes.length === index && check(changes),
      // Record the postcondition synchronously with the next snapshot as well
      // as checking live state. A subsequent reversion cannot hide a mismatch.
      observe: () => {
        if (observed === changes.length) delete globalThis.__matrixBatch;
        else observed = check(changes) ? changes.length : -1;
      },
      verify: completed => {
        const ok = observed === completed && changes.length === completed && check(changes);
        if (!ok || completed === targets.length) delete globalThis.__matrixBatch;
        return ok;
      },
      prepare: (index, id, operation, value) => {
        if (index !== changes.length || id !== targets[index] || value !== values[index] || !check(changes)) return false;
        const {element, choice} = form.visible.get(id);
        if (choice.operation !== operation || !eligible({element, choice})) return false;
        if (operation === 'click' ? value !== null : !value) return false;
        if (operation === 'select' && (element.value === value
            || choice.options.filter(o => o.value === value && !o.disabled).length !== 1)) return false;
        changes.push({element, operation, value});
        return true;
      },
      ready: index => changes.length === index + 1 && check(changes.slice(0, index))
    };
    return true;
  };
  globalThis.__matrixBatch?.observe();
  return {...snapshot, enterTargets, submitTargets};
})
