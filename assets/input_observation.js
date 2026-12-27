((goal, inspectOnly = false) => {
  // A named DOM element is not the isolated world's target resolver.
  const target = globalThis.__matrixTarget;
  if (typeof target !== 'function' || !Object.hasOwn(target, 'observe')) return null;
  return target.observe(goal, inspectOnly);
})
