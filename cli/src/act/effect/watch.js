function () {
  globalThis.stophiumWatch?.stop();
  const doc = this.ownerDocument ?? this, roots = new Set([doc]);
  for (let root = this.getRootNode(); root !== doc && root.host; root = root.host.getRootNode()) roots.add(root);
  const reach = node => { for (const element of node.querySelectorAll('*')) if (element.shadowRoot && !roots.has(element.shadowRoot)) { roots.add(element.shadowRoot); reach(element.shadowRoot); } };
  [...roots].forEach(reach);
  const fields = () => [...roots].flatMap(root => Array.from(root.querySelectorAll('input, select, textarea'), field => field.value + field.checked)).join('\n');
  const watch = {at: performance.now(), mutated: null, typed: false, scrolled: false, fields: fields()};
  const seen = what => () => { watch.at = performance.now(); watch[what] = what === 'mutated' ? watch.at : true; };
  const observer = new MutationObserver(seen('mutated'));
  const heard = [['scroll', seen('scrolled')], ['input', seen('typed')], ['change', seen('typed')]];
  for (const root of roots) {
    observer.observe(root, {subtree: true, childList: true, attributes: true, characterData: true});
    for (const [type, listener] of heard) root.addEventListener(type, listener, true);
  }
  watch.stop = () => { observer.disconnect(); for (const root of roots) for (const [type, listener] of heard) root.removeEventListener(type, listener, true); };
  watch.read = () => {
    const now = performance.now();
    return {mutated: watch.mutated === null ? null : now - watch.mutated, typed: watch.typed || fields() !== watch.fields, scrolled: watch.scrolled, since: now - watch.at};
  };
  globalThis.stophiumWatch = watch;
}
