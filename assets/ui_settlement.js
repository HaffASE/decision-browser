((control, operation, url) => {
  globalThis.__matrixSettle?.stop();
  if (location.href !== url) return 'document_changed';

  const combo = operation === 'fill' && control?.closest('[role="combobox"]');
  const owner = combo || control;
  const region = control?.form || control?.parentElement;
  const root = owner?.getRootNode();
  const referenced = () => {
    const ids = [owner, control].flatMap(element =>
      [element?.getAttribute('aria-controls'), element?.getAttribute('aria-owns')])
      .filter(Boolean).join(' ').slice(0, 1024).trim().split(/\s+/).slice(0, 8);
    return [...new Set(ids.map(id => root?.getElementById?.(id)).filter(Boolean))];
  };
  const visible = element => {
    if (!element?.isConnected || element.closest('[hidden],[inert]')) return false;
    const bounds = element.getBoundingClientRect();
    const style = getComputedStyle(element);
    return bounds.width > 0 && bounds.height > 0
      && style.visibility === 'visible' && style.display !== 'none';
  };
  const suggestions = references => references.flatMap(list => {
    if (!visible(list)) return [];
    return Array.from(list.querySelectorAll('[role="option"],option')).slice(0, 32)
      .filter(option => visible(option) && !option.matches(':disabled,[aria-disabled="true"]'))
      .map(option => [option, (option.getAttribute('aria-label') || option.textContent).slice(0, 256)]);
  });
  const position = () => {
    const bounds = control?.getBoundingClientRect();
    return [scrollX, scrollY, bounds?.x, bounds?.y, bounds?.width, bounds?.height].join(',');
  };
  const initialReferences = referenced();
  const initiallyVisible = initialReferences.filter(visible);
  const initialOptions = combo ? suggestions(initialReferences) : [];
  const initiallyExpanded = owner?.getAttribute('aria-expanded') === 'true';
  const initialPosition = position();
  let changed = false;
  const observer = new MutationObserver(() => { changed = true; });
  for (const element of new Set([owner, region, ...initialReferences])) {
    if (element && element !== document.body && element !== document.documentElement)
      observer.observe(element, { childList: true, subtree: true, attributes: true, characterData: true });
  }
  const stop = () => { observer.disconnect(); delete globalThis.__matrixSettle; };
  const sample = () => {
    if (location.href !== url) return 'document_changed';
    const currentReferences = referenced();
    const expanded = owner?.getAttribute('aria-expanded') === 'true';
    if (combo) {
      const currentOptions = suggestions(currentReferences);
      if (currentOptions.length > 0 && (!initiallyExpanded && expanded
        || currentOptions.length !== initialOptions.length
        || currentOptions.some(([node, label], index) =>
          node !== initialOptions[index][0] || label !== initialOptions[index][1])))
        return 'ready';
      if ((initiallyExpanded || initialOptions.length > 0)
        && !expanded && currentOptions.length === 0) return 'ready';
      return 'pending';
    }
    if (currentReferences.some(element => element.getAttribute('aria-busy') === 'true'))
      return 'pending';
    const currentlyVisible = currentReferences.filter(visible);
    if (currentReferences.length && !currentlyVisible.length) return 'pending';
    const referencesChanged = initiallyVisible.length !== currentlyVisible.length
      || currentlyVisible.some((element, index) => element !== initiallyVisible[index]);
    return changed || observer.takeRecords().length > 0 || referencesChanged || position() !== initialPosition
      ? 'ready' : 'pending';
  };
  globalThis.__matrixSettle = {
    stop,
    poll() {
      const result = sample();
      if (result !== 'pending') stop();
      return result;
    }
  };
  return combo ? 'combobox' : 'ordinary';
})
