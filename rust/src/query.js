(steps) => {
  const implicitRoles = {
    button: 'button, input[type=button i], input[type=submit i], input[type=reset i], input[type=image i]',
    link: 'a[href], area[href]',
    heading: 'h1, h2, h3, h4, h5, h6',
    textbox: 'textarea, input:not([type]), input[type=text i], input[type=email i], input[type=tel i], input[type=url i], input[type=password i]',
    searchbox: 'input[type=search i]',
    checkbox: 'input[type=checkbox i]',
    radio: 'input[type=radio i]',
    combobox: 'select:not([multiple])',
    listbox: 'select[multiple]',
    option: 'option',
    list: 'ul, ol, menu',
    listitem: 'li',
    img: 'img:not([alt=""])',
    navigation: 'nav',
    main: 'main',
    form: 'form',
    dialog: 'dialog',
    table: 'table',
    row: 'tr',
    cell: 'td',
    columnheader: 'th',
    slider: 'input[type=range i]',
    spinbutton: 'input[type=number i]',
  };
  const namedByContent = ['button', 'link', 'heading', 'checkbox', 'radio', 'option', 'listitem', 'row', 'cell', 'columnheader', 'tab', 'menuitem', 'switch', 'treeitem'];
  const unread = 'script, style, noscript, template';
  const normalize = (text) => (text ?? '').replace(/\s+/g, ' ').trim().toLowerCase();
  const textOf = (element) => [...element.childNodes]
    .map((node) => {
      if (node.nodeType === Node.TEXT_NODE) return node.data;
      return node.nodeType === Node.ELEMENT_NODE && !node.matches(unread) ? textOf(node) : '';
    })
    .join('');

  const byText = (root, needle) => {
    const has = (element) => !element.matches(unread) && normalize(textOf(element)).includes(needle);
    const found = [];
    const visit = (element) => {
      const inside = [...element.children].filter(has);
      if (inside.length === 0) found.push(element);
      else inside.forEach(visit);
    };
    const start = root === document ? [document.body] : [...root.children];
    start.filter((element) => element && has(element)).forEach(visit);
    return found;
  };

  const hasRole = (element, role) => {
    const explicit = element.getAttribute('role')?.trim().split(/\s+/)[0].toLowerCase();
    return explicit ? explicit === role : Boolean(implicitRoles[role]) && element.matches(implicitRoles[role]);
  };
  const nameOf = (element, role) => {
    const labelledBy = element.getAttribute('aria-labelledby');
    if (labelledBy) return labelledBy.split(/\s+/).map((id) => document.getElementById(id)?.textContent).join(' ');
    const label = element.getAttribute('aria-label') || [...(element.labels ?? [])].map(textOf).join(' ');
    if (label.trim()) return label;
    if (element.matches('input[type=button i], input[type=submit i], input[type=reset i]')) return element.value;
    if (element.matches('img, area, input[type=image i]')) return element.alt;
    const content = namedByContent.includes(role) ? textOf(element) : '';
    return content.trim() ? content : element.title || element.placeholder;
  };
  const hidden = (element) => element.closest('[aria-hidden=true i]') !== null
    || !(element.closest('select') ?? element).checkVisibility({ visibilityProperty: true });
  const byRole = (root, { role, name }) => {
    const wanted = normalize(name);
    const candidates = root.querySelectorAll(implicitRoles[role] ? `[role], ${implicitRoles[role]}` : '[role]');
    return [...candidates].filter((element) => hasRole(element, role) && !hidden(element)
      && normalize(nameOf(element, role)).includes(wanted));
  };

  const match = (root, step) => {
    if ('css' in step) return [...root.querySelectorAll(step.css)];
    if ('text' in step) return byText(root, normalize(step.text));
    return byRole(root, step.role);
  };
  const inDocumentOrder = (first, second) => (first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_PRECEDING ? 1 : -1);
  let found = [document];
  for (const step of steps) {
    found = 'nth' in step
      ? found.slice(step.nth, step.nth + 1)
      : [...new Set(found.flatMap((root) => match(root, step)))].sort(inDocumentOrder);
  }
  return found;
}
