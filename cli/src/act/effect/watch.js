function () {
  globalThis.stophiumWatch?.stop();
  const doc = this.ownerDocument ?? this, roots = new Set([doc]);
  for (let root = this.getRootNode(); root !== doc && root.host; root = root.host.getRootNode()) roots.add(root);
  const reach = node => { for (const element of node.querySelectorAll('*')) if (element.shadowRoot && !roots.has(element.shadowRoot)) { roots.add(element.shadowRoot); reach(element.shadowRoot); } };
  [...roots].forEach(reach);
  const fields = () => [...roots].flatMap(root => Array.from(root.querySelectorAll('input, select, textarea'), field => field.value + field.checked)).join('\n');
  const watch = {at: performance.now(), mutated: null, typed: false, scrolled: false, fields: fields(), shown: []};
  const seen = what => () => { watch.at = performance.now(); watch[what] = what === 'mutated' ? watch.at : true; };
  const hidden = ['SCRIPT', 'STYLE', 'TEMPLATE', 'NOSCRIPT'];
  const words = node => node.nodeType === 3 ? (node.parentElement?.checkVisibility() ? node.data : '')
    : hidden.includes(node.nodeName) || !node.checkVisibility?.() ? '' : node.innerText ?? '';
  const note = node => {
    const text = words(node).replace(/\s+/g, ' ').trim();
    if (text && watch.shown.join(' ').length < 300 && !watch.shown.includes(text)) watch.shown.push(text);
  };
  const observer = new MutationObserver(records => {
    seen('mutated')();
    for (const record of records) (record.type === 'characterData' ? [record.target] : record.addedNodes).forEach(note);
  });
  const heard = [['scroll', seen('scrolled')], ['input', seen('typed')], ['change', seen('typed')]];
  for (const root of roots) {
    observer.observe(root, {subtree: true, childList: true, attributes: true, characterData: true});
    for (const [type, listener] of heard) root.addEventListener(type, listener, true);
  }
  watch.stop = () => { observer.disconnect(); for (const root of roots) for (const [type, listener] of heard) root.removeEventListener(type, listener, true); };
  const saw = typing => {
    const typed = watch.typed || fields() !== watch.fields;
    return watch.mutated !== null || (typed && !typing) ? 'changed' : watch.scrolled ? 'scrolled' : typing ? 'typed' : 'unchanged';
  };
  watch.seen = () => ({seen: saw(false), shown: watch.shown.join(' · ')});
  const tick = next => { const {port1, port2} = new MessageChannel(); port1.onmessage = next; port2.postMessage(null); };
  const frame = () => new Promise(next => {
    if (doc.hidden) return tick(next);
    const done = () => { clearTimeout(late); doc.removeEventListener('visibilitychange', done); next(); };
    const late = setTimeout(done, 100);
    doc.addEventListener('visibilitychange', done);
    requestAnimationFrame(done);
  });
  const turn = () => new Promise(next => doc.hidden ? tick(next) : setTimeout(next));
  watch.settle = async ({typing, frames, acted, react, margin, limit}) => {
    const start = performance.now();
    watch.acted ??= start - acted;
    let still = 0, last = start;
    for (;;) {
      await frame();
      const now = performance.now();
      still = watch.at > last ? 0 : still + 1;
      last = now;
      const answered = watch.mutated !== null && watch.mutated > watch.acted + margin;
      const waiting = react > 0 && !answered && now < watch.acted + react;
      let held = still >= frames && !waiting;
      if (held) {
        await turn();
        held = watch.at <= last;
        if (!held) [still, last] = [0, performance.now()];
      }
      if (held || now - start >= limit) return {...watch.seen(), seen: saw(typing), still: held};
    }
  };
  globalThis.stophiumWatch = watch;
}
