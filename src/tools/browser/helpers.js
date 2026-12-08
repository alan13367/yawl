// Page helpers, sent with each call that needs them so nothing is left behind
// in the page under test. All but `show` run in a world of their own, which
// shares the document but none of the page's variables. Results are `{miss}`
// for a condition worth waiting for, `{fail}` for one that waiting cannot fix,
// or the value itself.
(() => {
  const norm = (text) => (text ?? '').trim().replace(/\s+/g, ' ');
  const cut = (text, limit) => (text.length > limit ? `${text.slice(0, limit)}…` : text);

  // Whether a box leaves no room for what is in it, like a closed accordion.
  // The page's own overflow belongs to the window.
  const shut = (box, style) =>
    style.overflow !== 'visible' &&
    !/^(inline|contents)$/.test(style.display) &&
    box !== document.body &&
    box !== document.documentElement &&
    box.offsetWidth !== undefined &&
    !(box.clientWidth && box.clientHeight);
  const shutIn = (element) => {
    let { position } = getComputedStyle(element);
    for (let box = element.parentElement; box && position !== 'fixed'; box = box.parentElement) {
      const style = getComputedStyle(box);
      // An absolute position escapes the boxes that have none.
      if (position === 'absolute' && style.position === 'static') continue;
      if (shut(box, style)) return true;
      position = style.position;
    }
    return false;
  };
  const visible = (element) =>
    element.checkVisibility({ visibilityProperty: true }) &&
    [...element.getClientRects()].some((rect) => rect.width > 0 && rect.height > 0) &&
    !shutIn(element);

  // The document and every open shadow root inside it.
  const roots = (root = document) => [
    root,
    ...[...root.querySelectorAll('*')]
      .filter((element) => element.shadowRoot)
      .flatMap((element) => roots(element.shadowRoot)),
  ];
  const all = (selector) => roots().flatMap((root) => [...root.querySelectorAll(selector)]);

  const CONTROLS =
    'button,a,input,select,textarea,summary,label,option,[onclick],[role=button],[role=link],' +
    '[role=tab],[role=menuitem],[role=option],[role=checkbox],[role=radio],[role=switch]';
  // Line breaks and case depend on the styles, so neither counts.
  const squeeze = (text) => (text ?? '').replace(/\s+/g, '').toLowerCase();

  // Exact names before partial ones, and controls before plain text.
  const named = (text, partial) => {
    const wanted = squeeze(text);
    if (!wanted) return undefined;
    const groups = [all(CONTROLS), all(':not(html,head,head *,script,style,noscript,template)')];
    for (const exact of partial ? [true, false] : [true]) {
      const matches = (element, content) =>
        [
          element.tagName === 'INPUT' ? element.value : content,
          element.getAttribute('aria-label'),
          element.getAttribute('placeholder'),
        ].some((name) => (exact ? squeeze(name) === wanted : squeeze(name).includes(wanted)));
      for (const group of groups) {
        const found = group.filter((element) => matches(element, element.textContent));
        // Everything around hidden text has that text too, so only the innermost
        // matches count: those the next one, in document order, is not inside.
        const best = found.find(
          (element, index) =>
            !element.contains(found[index + 1] ?? null) &&
            visible(element) &&
            matches(element, element.innerText ?? element.textContent),
        );
        if (best) return best;
      }
    }
    return undefined;
  };
  const select = (selector) => {
    try {
      return all(selector);
    } catch {
      return undefined;
    }
  };
  const find = (selector) => {
    if (selector.startsWith('text=')) {
      return named(selector.slice(5).replace(/^\s*(["'])(.*)\1\s*$/, '$2'), true);
    }
    const found = select(selector) ?? [];
    // Models often leave out `text=`.
    return found.find(visible) ?? found[0] ?? named(selector, false);
  };

  const ready = (selector) => {
    const element = find(selector);
    if (element) return visible(element) ? { element } : { miss: 'found but hidden' };
    if (!selector.startsWith('text=')) {
      if (named(selector, true)) {
        return { miss: `not found, except inside a longer text (which "text=${selector}" matches)` };
      }
      if (!select(selector)) return { miss: 'neither a valid selector nor text on the page' };
    }
    const painted = all('canvas').some(visible);
    return { miss: painted ? 'not found (what a canvas paints has only an x,y position)' : 'not found' };
  };
  const describe = (element) =>
    cut(
      element.tagName.toLowerCase() +
        (element.id ? `#${element.id}` : '') +
        [...element.classList].slice(0, 2).map((name) => `.${name}`).join(''),
      120,
    );

  const topmost = (x, y) => {
    let hit = document.elementFromPoint(x, y);
    for (let inner; (inner = hit?.shadowRoot?.elementFromPoint(x, y)) && inner !== hit; ) hit = inner;
    return hit;
  };
  const under = (x, y) => {
    const hit = topmost(x, y);
    const found = hit?.closest(CONTROLS);
    return cut((found && control(found)) || (hit ? describe(hit) : 'nothing'), 200);
  };

  const seen = (selector) => {
    const { miss } = ready(selector);
    return miss ? { miss } : {};
  };

  // Like `contains`, but also up through shadow roots and slots.
  const within = (node, ancestor) => {
    while (node && node !== ancestor) node = node.assignedSlot ?? node.parentNode ?? node.host;
    return Boolean(node);
  };
  // The middle of the element, if the pointer would reach it there. Reaching
  // only something around it would not click it.
  const middle = (element) => {
    const rect = [...element.getClientRects()].find((r) => r.width > 0 && r.height > 0);
    const x = rect.x + rect.width / 2;
    const y = rect.y + rect.height / 2;
    const hit = topmost(x, y);
    if (!hit) return { miss: 'outside the viewport' };
    const own = element.closest(CONTROLS) ?? element;
    const reaches = within(hit, own) || hit.closest('label')?.control === own;
    return reaches ? { x, y } : { miss: `covered by ${describe(hit)}` };
  };
  // Where to click. The page scrolls only when it must, so positions read from
  // an earlier screenshot stay right.
  const point = (selector) => {
    const { element, miss } = ready(selector);
    if (miss) return { miss };
    const own = element.closest(CONTROLS);
    // Also inside a disabled fieldset, and the label of a disabled field.
    if ((own?.control ?? own)?.matches(':disabled')) return { miss: 'disabled' };
    element.scrollIntoViewIfNeeded();
    const found = middle(element);
    if (!found.miss) return found;
    // A sticky header may cover what is already in view.
    element.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
    return middle(element);
  };
  // Where to drop. Scrolling now would move what is about to be dragged.
  const drop = (selector) => {
    const { element, miss } = ready(selector);
    if (miss) return { miss };
    const rect = element.getBoundingClientRect();
    const at = { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
    const inside = at.x >= 0 && at.y >= 0 && at.x < innerWidth && at.y < innerHeight;
    return inside ? at : { fail: `${selector} is out of view from there; use a larger width or height` };
  };

  // The checkbox, radio button, or switch an element is or labels.
  const toggle = (element) =>
    [element, element?.closest('label')?.control, element?.closest('[aria-checked]')].find(
      (one) => /^(checkbox|radio)$/.test(one?.type) || one?.hasAttribute('aria-checked'),
    );
  const isOn = (box) => box.checked === true || box.getAttribute('aria-checked') === 'true';
  const checked = (selector) => {
    const { element, miss } = ready(selector);
    if (miss) return { miss };
    const box = toggle(element);
    return box ? { on: isOn(box) } : { fail: `${describe(element)} is not a checkbox; use click` };
  };
  // For a look after the click, when the selector may find another one. A box
  // that is gone, like a finished task, was clicked.
  const toggled = (selector) => toggle(find(selector));
  const stays = (box, on) => box.isConnected && isOn(box) === on;

  const PICKED = /^(date|time|month|week|datetime-local|color|range)$/;
  const changed = (element) => {
    element.dispatchEvent(new Event('input', { bubbles: true }));
    element.dispatchEvent(new Event('change', { bubbles: true }));
  };
  // What a field has instead of `text`: a number field drops letters, a slider
  // stops at its end, and a page may format what is typed.
  const instead = (element, text) => {
    const wanted = element.type === 'color' ? text.toLowerCase() : text.replace(/\r\n?/g, '\n');
    const differs = typeof element.value === 'string' && element.value !== wanted;
    return differs ? cut(element.value, 200) : null;
  };
  const focused = () => {
    let element = document.activeElement;
    while (element?.shadowRoot?.activeElement) element = element.shadowRoot.activeElement;
    return element;
  };
  // Sets pickers and selects directly; focuses and selects text fields so the
  // browser can type into them like a user.
  const fill = (selector, text) => {
    const { element: found, miss } = ready(selector);
    if (miss) return { miss };
    const element = (found.tagName === 'LABEL' && found.control) || found;
    if (element.matches(':disabled')) return { miss: 'disabled' };
    if (element.readOnly) return { miss: 'read-only' };
    if (element.tagName === 'SELECT') {
      const options = [...element.options];
      const matching = [
        ...options.filter((o) => o.value === text),
        ...options.filter((o) => norm(o.text) === norm(text)),
      ];
      if (!matching.length) {
        const offered = cut(options.map((o) => norm(o.text)).join(', '), 500);
        return { miss: `no option "${text}"; it has ${offered}` };
      }
      const option = matching.find((o) => !o.matches(':disabled'));
      if (!option) return { miss: `option "${text}" is disabled` };
      element.selectedIndex = option.index;
      changed(element);
      const now = element.selectedOptions[0];
      return { done: true, instead: now === option ? null : cut(norm(now?.text), 200) };
    }
    if (element.tagName === 'INPUT') {
      if (/^(checkbox|radio|button|submit|reset|file|image)$/.test(element.type)) {
        return { fail: `cannot fill a ${element.type} input; use click or eval` };
      }
      if (PICKED.test(element.type)) {
        element.value = text;
        if (text && !element.value) return { fail: `"${text}" is not a valid ${element.type} value` };
        changed(element);
        return { done: true, instead: instead(element, text) };
      }
    } else if (element.tagName !== 'TEXTAREA' && !element.isContentEditable) {
      return { fail: `${describe(element)} is not a form field` };
    }
    element.scrollIntoViewIfNeeded();
    // Only the outermost editable element takes the focus.
    let host = element;
    while (!element.select && host.parentElement?.isContentEditable) host = host.parentElement;
    host.focus();
    if (element.select) element.select();
    else getSelection().selectAllChildren(element);
    // What is typed goes wherever the focus is.
    return host.contains(host.getRootNode().activeElement) ? {} : { miss: 'it does not take the focus' };
  };

  // Whether these are words, perhaps a file's, of which one is no HTML element.
  const isLabel = (text) =>
    /^[\w-]+( [\w-]+)*(\.(png|jpe?g|webp))?$/i.test(text) &&
    text.split(/[ .]/).some((word) => {
      try {
        return document.createElement(word) instanceof HTMLUnknownElement;
      } catch {
        return true;
      }
    });
  // The element's box in document coordinates, for a cropped screenshot. Many
  // models give a screenshot a name, and waiting for that is a waste of time.
  const box = (selector) => {
    const { element, miss } = ready(selector);
    if (miss) return isLabel(selector) && !find(selector) ? { label: true } : { miss };
    const rect = element.getBoundingClientRect();
    return { x: rect.x + scrollX, y: rect.y + scrollY, width: rect.width, height: rect.height };
  };

  const ROLES = { A: 'link', BUTTON: 'button', SELECT: 'select', TEXTAREA: 'textbox', SUMMARY: 'button' };
  // A label around a list would otherwise read its options too.
  const labelled = (label) => {
    const copy = label?.cloneNode(true);
    copy?.querySelectorAll('select, textarea').forEach((inner) => inner.remove());
    return copy?.textContent;
  };
  const control = (element) => {
    const tag = element.tagName;
    const quote = (text) => `"${norm(text).slice(0, 80)}"`;
    const at = element.id
      ? ` #${CSS.escape(element.id)}`
      : element.getAttribute('name')
        ? ` [name=${JSON.stringify(element.getAttribute('name'))}]`
        : '';
    if (tag === 'CANVAS') return `canvas ${element.width}x${element.height}${at}`;
    if (tag === 'IFRAME' || tag === 'VIDEO' || tag === 'AUDIO') {
      return `${tag.toLowerCase()} ${element.src.slice(0, 120)}${at}`;
    }
    if (tag === 'IMG') {
      const broken = element.complete && !element.naturalWidth;
      return broken ? `broken image ${element.src.slice(0, 120)}` : element.alt && `image ${quote(element.alt)}`;
    }
    const field = /^(INPUT|SELECT|TEXTAREA)$/.test(tag);
    const button = tag === 'INPUT' && /^(button|submit|reset)$/.test(element.type);
    let role = element.getAttribute('role');
    if (!/^(button|link|tab|menuitem|option|checkbox|radio|switch|textbox)$/.test(role)) role = ROLES[tag];
    if (tag === 'INPUT') {
      const typed = /^(text|search|email|url|tel|password|number)$/.test(element.type);
      role = button ? 'button' : typed ? 'textbox' : element.type;
    }
    if (!role || (tag === 'A' && !element.href)) return undefined;
    const name =
      element.getAttribute('aria-label') ||
      (button ? element.value || element.type : '') ||
      (field
        ? labelled(element.labels?.[0]) || element.placeholder
        : element.innerText || element.querySelector('img')?.alt) ||
      element.title;
    let state = '';
    if (element.checked || element.getAttribute('aria-checked') === 'true') state += ' checked';
    else if (field && !button && element.value && !/^(checkbox|radio)$/.test(element.type)) {
      state += element.type === 'password' ? ' filled' : ` = ${quote(element.value)}`;
    }
    if (element.matches(':disabled')) state += ' disabled';
    return `${role} ${quote(name)}${at}${state}`;
  };

  // The visible page as text, with its controls in brackets.
  const outline = (limit) => {
    const lines = [];
    let line = '';
    let size = 0;
    let full = false;
    const flush = () => {
      const text = norm(line);
      line = '';
      if (!text) return;
      lines.push(text);
      size += text.length + 1;
    };
    const walk = (node, hidden) => {
      full ||= size + line.length > limit;
      if (full) return;
      if (node.nodeType === Node.TEXT_NODE) {
        // Indentation must not use up the limit.
        if (!hidden) line = (line + node.data).replace(/\s+/g, ' ');
        return;
      }
      if (node.nodeType !== Node.ELEMENT_NODE) return;
      if (/^(script|style|noscript|template|title|desc)$/i.test(node.tagName)) return;
      const style = getComputedStyle(node);
      if (style.display === 'none') return;
      hidden = style.visibility !== 'visible';
      const found = !hidden && control(node);
      if (found) {
        line += ` [${found}] `;
        return;
      }
      if (shut(node, style)) return;
      const heading = /^H([1-6])$/.exec(node.tagName);
      const cell = style.display === 'table-cell';
      const block = !cell && !/^(inline|contents)/.test(style.display);
      if (block) flush();
      else if (style.display !== 'inline') line += ' ';
      if (heading) line += `${'#'.repeat(heading[1])} `;
      const assigned = node.tagName === 'SLOT' ? node.assignedNodes() : [];
      for (const child of assigned.length ? assigned : (node.shadowRoot ?? node).childNodes) {
        walk(child, hidden);
      }
      if (block) flush();
      else if (cell) line += ' | ';
      else if (style.display !== 'inline') line += ' ';
    };
    if (document.body) walk(document.body, false);
    flush();
    const text = lines.join('\n');
    return full || text.length > limit ? `${text.slice(0, limit)}\n[outline truncated]` : text;
  };
  const place = () => `${cut(location.href, 300)} "${cut(document.title, 200)}"`;

  // A readable form of an `eval` result. This runs among the page's variables,
  // where `Node` or `Map` may be a class of its own, so types go by their tag.
  // What JSON lacks is marked, to be shown without quotes.
  const bare = (text) => `\0${text}`;
  const plain = (value) => {
    if (value === undefined || (typeof value === 'number' && value - value !== 0)) return bare(value);
    if (typeof value === 'bigint') return bare(`${value}n`);
    if (typeof value === 'function') return `function ${value.name}`;
    if (typeof value === 'symbol') return value.toString();
    if (typeof value !== 'object') return value;
    const type = {}.toString.call(value).slice(8, -1);
    if (type.endsWith('Element')) return value.outerHTML.slice(0, 2000);
    if (/^(Text|Comment|DocumentFragment|ShadowRoot)$/.test(type)) return value.textContent;
    if (/^(Error|DOMException)$/.test(type)) return `${value.stack || value}`;
    if (type === 'Map') return Object.fromEntries(value);
    if (/^(Set|NodeList|HTMLCollection|\w+\d+(Clamped)?Array)$/.test(type)) return [...value];
    return value;
  };
  const show = (value, limit) => {
    let text;
    try {
      const top = plain(value);
      text =
        typeof top === 'string'
          ? top
          : JSON.stringify(top, (_, inner) => plain(inner)).replace(/"\\u0000([^"]*)"/g, '$1');
    } catch {
      text = `${value}`;
    }
    return text.length > limit ? `${text.slice(0, limit)}… [truncated]` : text;
  };

  return {
    under, seen, point, drop, checked, toggled, stays, fill, focused, instead, box, outline, place, show,
  };
})()
