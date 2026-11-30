// @ts-nocheck
/**
 * Functions that run inside a page. The service sends each one's source text through CDP
 * `Runtime.evaluate` (`pageCall` in browser-service.js), so every function here is
 * self-contained: it uses its arguments and the page's globals, nothing from this module.
 *
 * Why `Runtime.evaluate` and not `DOMSnapshot.captureSnapshot`: the snapshot domain returns every
 * requested style for every node as used values, so it cannot tell `width: auto` from a width the
 * page set, cannot leave out what the element would get anyway, and knows nothing of the
 * framework's component names. In the page all of that is one walk: `computedStyleMap()` gives
 * computed values (`auto`, `50%`, `1fr`), a scratch element gives each tag's built-in style, and
 * the component names sit on the elements. The walk is synchronous, so a navigation cannot land
 * in the middle of it; the page's address is read in the same call as its elements.
 */

/**
 * `browser.capture`: the visible elements of the page in document order.
 *
 * Left out, by rule and not by size: elements that are not drawn (`display: none`, hidden by
 * `visibility` or `content-visibility`, an empty box with nothing visible inside), `script`,
 * `style`, `noscript`, `template`, the inside of closed shadow roots and of frames from another
 * origin (such a frame is one empty box). `display: contents` wrappers and hidden wrappers are
 * not nodes; their visible children belong to the nearest node above.
 *
 * A style is left out when the redrawn element would have that value anyway: a property that is
 * not inherited when it equals the tag's built-in value, an inherited one when it equals the
 * parent node's value and the tag does not set it itself.
 *
 * A page with more elements than `limits.maxNodes` (or more text than `limits.maxChars`) is cut
 * by depth, never by position: every element down to one depth is returned, and each element at
 * that depth that had visible children carries their rendered text in `text` and is listed in
 * `collapsed`. `omitted` counts the elements folded away.
 *
 * @param {{ maxNodes: number, maxChars: number }} limits
 * @param {(el: Element, nearest: boolean) => string} componentOf
 */
export function capturePage(limits, componentOf) {
  const doc = document;
  const rootEl = doc.documentElement;
  if (!rootEl) return null;
  const SVG_NS = 'http://www.w3.org/2000/svg';
  const HTML_NS = 'http://www.w3.org/1999/xhtml';
  const SKIPPED = new Set(['script', 'style', 'noscript', 'template']);
  // Elements whose child nodes are fallback or source text, not what is drawn.
  const NO_CONTENT = new Set(['iframe', 'frame', 'textarea', 'select', 'video', 'audio', 'canvas', 'object', 'embed']);
  // Tags never created as a scratch element: creating them loads or runs something.
  const NO_PROBE = new Set(['iframe', 'frame', 'object', 'embed', 'script', 'link', 'style', 'img', 'video', 'audio', 'source', 'track']);
  const ATTRS = ['id', 'class', 'href', 'src', 'alt', 'type', 'value', 'placeholder', 'role', 'aria-label',
    'data-cx', 'data-testid', 'data-test-id', 'data-test', 'data-qa', 'data-cy'];
  const SIDES = ['top', 'right', 'bottom', 'left'];
  const CORNERS = ['top-left', 'top-right', 'bottom-right', 'bottom-left'];
  const INHERITED = ['color', 'font-family', 'font-size', 'font-weight', 'font-style', 'line-height', 'letter-spacing',
    'text-align', 'text-transform', 'white-space', 'list-style-type', 'border-collapse'];
  // Read from getComputedStyle.
  const PLAIN = ['display', 'position', 'float', 'clear', 'box-sizing', 'flex-direction', 'flex-wrap', 'justify-content',
    'align-items', 'align-content', 'align-self', 'justify-items', 'justify-self', 'flex-grow', 'flex-shrink', 'order',
    'grid-auto-flow', 'grid-column-start', 'grid-column-end', 'grid-row-start', 'grid-row-end', 'background-color',
    'background-image', 'box-shadow', 'opacity', 'object-fit', 'z-index', 'vertical-align', 'text-overflow', 'transform',
    'filter', 'backdrop-filter', 'aspect-ratio'];
  // Read from computedStyleMap: the value the page set (`auto`, `50%`, `1fr`), not the pixels it came to.
  const COMPUTED = ['width', 'height', 'min-width', 'min-height', 'max-width', 'max-height', 'flex-basis',
    'grid-template-columns', 'grid-template-rows', 'grid-template-areas', 'grid-auto-columns', 'grid-auto-rows'];
  // Read for every element, written only with the property they belong to.
  const EXTRA = ['row-gap', 'column-gap', 'overflow-x', 'overflow-y', 'text-decoration-line', 'text-decoration',
    'transform-origin', 'background-size', 'background-position', 'background-repeat'];

  const round = (value) => Math.round(value * 100) / 100;
  const same = (list) => list.every((value) => value === list[0]);
  /** Four values in the order of a CSS shorthand (top right bottom left, or the four corners). */
  const four = (list) => {
    if (same(list)) return list[0];
    if (list[0] === list[2] && list[1] === list[3]) return `${list[0]} ${list[1]}`;
    return list.join(' ');
  };

  /** Every style this capture knows of one element, by longhand name. */
  const read = (el) => {
    const win = el.ownerDocument.defaultView || window;
    const cs = win.getComputedStyle(el);
    let map = null;
    try {
      map = el.computedStyleMap();
    } catch {
      map = null;
    }
    const used = (prop) => cs.getPropertyValue(prop);
    const computed = (prop) => {
      if (map) {
        try {
          const value = map.get(prop);
          if (value !== null && value !== undefined) return String(value);
        } catch {
          // A value the typed model cannot express: the used value stands in.
        }
      }
      return used(prop);
    };
    const out = {};
    for (const prop of INHERITED) out[prop] = prop === 'line-height' ? computed(prop) : used(prop);
    for (const prop of PLAIN) out[prop] = used(prop);
    for (const prop of COMPUTED) out[prop] = computed(prop);
    for (const prop of EXTRA) out[prop] = used(prop);
    for (const side of SIDES) {
      out[`padding-${side}`] = used(`padding-${side}`);
      out[`margin-${side}`] = computed(`margin-${side}`);
      out[`border-${side}-width`] = used(`border-${side}-width`);
      out[`border-${side}-style`] = used(`border-${side}-style`);
      out[`border-${side}-color`] = used(`border-${side}-color`);
      out[side] = computed(side);
    }
    for (const corner of CORNERS) out[`border-${corner}-radius`] = used(`border-${corner}-radius`);
    return out;
  };

  // The scratch root: a closed shadow root under a host with every property at its initial value
  // and no box. An element put there gets the browser's built-in style for its tag and nothing
  // from the page's style sheets. It exists only while this function runs.
  let scratchHost = null;
  let scratch = null;
  const baselines = new Map();
  const baselineOf = (key, make) => {
    const known = baselines.get(key);
    if (known) return known;
    if (!scratch) {
      scratchHost = doc.createElement('div');
      scratchHost.style.cssText = 'all:initial!important;display:none!important';
      scratch = scratchHost.attachShadow({ mode: 'closed' });
      rootEl.appendChild(scratchHost);
    }
    let probe;
    try {
      probe = make();
    } catch {
      probe = doc.createElement('span');
    }
    scratch.appendChild(probe);
    const styles = read(probe);
    probe.remove();
    baselines.set(key, styles);
    return styles;
  };
  /** The built-in style of an element's tag (and of what changes it: a link's href, an input's type). */
  const baseline = (el) => {
    const tag = el.localName;
    // A custom element's constructor is the page's code, so its tag is never created here; it
    // and the tags that load something are compared with a plain inline element, which only
    // means a few more styles are written.
    if (tag.includes('-') || NO_PROBE.has(tag)) return baselineOf('span', () => doc.createElement('span'));
    const ns = el.namespaceURI;
    if (ns && ns !== HTML_NS) return baselineOf(`${ns}|${tag}`, () => doc.createElementNS(ns, tag));
    const type = tag === 'input' || tag === 'button' ? (el.getAttribute('type') || '').toLowerCase() : '';
    const linked = (tag === 'a' || tag === 'area') && el.hasAttribute('href');
    return baselineOf(`${tag}|${type}|${linked ? 'href' : ''}`, () => {
      const probe = doc.createElement(tag);
      if (type) probe.setAttribute('type', type);
      if (linked) probe.setAttribute('href', '#');
      return probe;
    });
  };

  /**
   * The styles to write for one element.
   * @param own the element's styles
   * @param base its tag's built-in styles
   * @param parent the parent node's styles, null at a document's root
   * @param initial the initial values
   * @param every write every inherited property (the root of a framed document, which inherits nothing)
   */
  const emit = (own, base, parent, initial, every) => {
    const out = {};
    for (const prop of INHERITED) {
      const value = own[prop];
      // A tag that sets the property itself (a heading's size, a button's font) always gets it
      // written: its built-in value depends on where it stands.
      if (every || base[prop] !== initial[prop] || value !== (parent ? parent[prop] : initial[prop])) out[prop] = value;
    }
    for (const prop of PLAIN) if (own[prop] !== base[prop]) out[prop] = own[prop];
    for (const prop of COMPUTED) if (own[prop] !== base[prop]) out[prop] = own[prop];
    for (const group of ['padding', 'margin']) {
      if (SIDES.some((side) => own[`${group}-${side}`] !== base[`${group}-${side}`])) out[group] = four(SIDES.map((side) => own[`${group}-${side}`]));
    }
    // An element without a border still has a border colour (its text colour), so borders are
    // compared only when either side has one.
    const bare = (styles) => SIDES.every((side) => styles[`border-${side}-width`] === '0px');
    const border = (styles) => SIDES.map((side) => `${styles[`border-${side}-width`]} ${styles[`border-${side}-style`]} ${styles[`border-${side}-color`]}`).join(', ');
    if (!(bare(own) && bare(base)) && border(own) !== border(base)) {
      const widths = SIDES.map((side) => own[`border-${side}-width`]);
      const kinds = SIDES.map((side) => own[`border-${side}-style`]);
      const colors = SIDES.map((side) => own[`border-${side}-color`]);
      if (same(widths) && same(kinds) && same(colors)) out.border = `${widths[0]} ${kinds[0]} ${colors[0]}`;
      else {
        out['border-width'] = four(widths);
        out['border-style'] = four(kinds);
        out['border-color'] = four(colors);
      }
    }
    const radii = CORNERS.map((corner) => own[`border-${corner}-radius`]);
    if (CORNERS.some((corner) => own[`border-${corner}-radius`] !== base[`border-${corner}-radius`])) {
      // An elliptical corner is two lengths; the shorthand would read them as two corners.
      if (radii.some((radius) => radius.includes(' '))) CORNERS.forEach((corner, index) => { out[`border-${corner}-radius`] = radii[index]; });
      else out['border-radius'] = four(radii);
    }
    if (own['row-gap'] !== base['row-gap'] || own['column-gap'] !== base['column-gap']) {
      out.gap = own['row-gap'] === own['column-gap'] ? own['row-gap'] : `${own['row-gap']} ${own['column-gap']}`;
    }
    if (own['overflow-x'] !== base['overflow-x'] || own['overflow-y'] !== base['overflow-y']) {
      out.overflow = own['overflow-x'] === own['overflow-y'] ? own['overflow-x'] : `${own['overflow-x']} ${own['overflow-y']}`;
    }
    if (own['text-decoration-line'] !== base['text-decoration-line']) {
      out['text-decoration'] = own['text-decoration-line'] === 'none' ? 'none' : own['text-decoration'];
    }
    if (own['background-image'] !== 'none') {
      out['background-size'] = own['background-size'];
      out['background-position'] = own['background-position'];
      out['background-repeat'] = own['background-repeat'];
    }
    if (own.transform !== 'none') out['transform-origin'] = own['transform-origin'];
    if (own.position !== 'static') {
      for (const side of SIDES) if (own[side] !== 'auto') out[side] = own[side];
    }
    return out;
  };

  /** Child nodes as they are drawn: an open shadow root's instead of the host's, a slot's assigned nodes. */
  const flat = (el) => {
    if (el.shadowRoot) return el.shadowRoot.childNodes;
    if (el.localName === 'slot' && typeof el.assignedNodes === 'function') {
      const assigned = el.assignedNodes();
      if (assigned.length) return assigned;
    }
    return el.childNodes;
  };

  /** One record per visible element, in document order. */
  const recs = [];
  /** Wrappers that are not nodes: true when their own text is drawn (`display: contents`), false when hidden. */
  const lifted = new Map();

  const walk = (el, parent, dx, dy, framed) => {
    const tag = el.localName;
    if (SKIPPED.has(tag) || el.hasAttribute('data-cortex-picker')) return;
    const win = el.ownerDocument.defaultView;
    if (!win) return;
    const cs = win.getComputedStyle(el);
    if (cs.display === 'none') return;
    const descend = (into, offsetX, offsetY) => {
      for (const kid of flat(el)) if (kid.nodeType === 1) walk(kid, into, offsetX, offsetY, false);
    };
    if (cs.display === 'contents') {
      lifted.set(el, true);
      descend(parent, dx, dy);
      return;
    }
    // Inside `content-visibility: hidden` (a closed <details>, a skipped section) nothing is drawn.
    if (typeof el.checkVisibility === 'function' && !el.checkVisibility()) return;
    if (cs.visibility !== 'visible') {
      // A hidden element can hold a child that turns visibility back on.
      lifted.set(el, false);
      descend(parent, dx, dy);
      return;
    }
    const rect = el.getBoundingClientRect();
    const index = recs.length;
    const rec = {
      el, parent, depth: parent < 0 ? 0 : recs[parent].depth + 1, kids: 0, svg: false, framed, id: -1, own: null,
      x: rect.left + dx, y: rect.top + dy, w: rect.width, h: rect.height,
    };
    recs.push(rec);
    if (parent >= 0) recs[parent].kids += 1;
    /** An empty box with nothing visible in it is not on the page. A line break is. */
    const dropIfEmpty = () => {
      if (recs.length - 1 !== index || (rect.width > 0 && rect.height > 0) || tag === 'br' || tag === 'wbr') return;
      for (const kid of el.childNodes) if (kid.nodeType === 3 && kid.nodeValue && kid.nodeValue.trim()) return;
      recs.pop();
      if (parent >= 0) recs[parent].kids -= 1;
    };
    if (tag === 'svg' && el.namespaceURI === SVG_NS) {
      rec.svg = true;
      dropIfEmpty();
      return;
    }
    if (tag === 'iframe' || tag === 'frame') {
      let inner = null;
      try {
        inner = el.contentDocument;
      } catch {
        inner = null;
      }
      // A frame from another origin has no document here: it stays one empty box.
      if (inner && inner.documentElement) {
        const left = rec.x + el.clientLeft + (parseFloat(cs.paddingLeft) || 0);
        const top = rec.y + el.clientTop + (parseFloat(cs.paddingTop) || 0);
        walk(inner.documentElement, index, left, top, true);
      }
      dropIfEmpty();
      return;
    }
    descend(index, dx, dy);
    dropIfEmpty();
  };

  const attrsOf = (el) => {
    const tag = el.localName;
    const out = {};
    for (const name of ATTRS) {
      let value = el.getAttribute(name);
      if (name === 'value' && (tag === 'input' || tag === 'textarea' || tag === 'select')) {
        // What the field shows now. A password, a hidden field or a chosen file is never read.
        const secret = tag === 'input' && (el.type === 'password' || el.type === 'hidden' || el.type === 'file');
        value = secret ? null : typeof el.value === 'string' && el.value !== '' ? el.value : null;
      } else if (name === 'href') {
        if (value !== null && typeof el.href === 'string' && el.href) value = el.href;
      } else if (name === 'src') {
        if (typeof el.currentSrc === 'string' && el.currentSrc) value = el.currentSrc;
        else if (value !== null && typeof el.src === 'string' && el.src) value = el.src;
      }
      if (value !== null) out[name] = value;
    }
    if (tag === 'input' && (el.type === 'checkbox' || el.type === 'radio') && el.checked) out.checked = 'true';
    const component = componentOf(el, false);
    if (component) out['data-component'] = component;
    return out;
  };

  /**
   * An inline SVG as markup that draws the same on its own: paint that came from the page's style
   * sheets is written onto the shapes, and symbols a `<use>` takes from elsewhere in the document
   * are copied in.
   */
  const svgText = (svg) => {
    let clone;
    try {
      clone = svg.cloneNode(true);
    } catch {
      return svg.outerHTML;
    }
    try {
      const win = svg.ownerDocument.defaultView || window;
      const paint = (from, to, props) => {
        const cs = win.getComputedStyle(from);
        for (const prop of props) to.style.setProperty(prop, cs.getPropertyValue(prop));
      };
      paint(svg, clone, ['color', 'fill', 'stroke', 'stroke-width']);
      const shapes = svg.querySelectorAll('*');
      const copies = clone.querySelectorAll('*');
      for (let index = 0; index < shapes.length && index < copies.length; index += 1) {
        const shape = shapes[index];
        if (shape instanceof win.SVGGeometryElement || shape instanceof win.SVGTextContentElement) {
          paint(shape, copies[index], ['fill', 'stroke', 'stroke-width', 'opacity']);
        }
      }
      const scope = svg.getRootNode();
      const taken = new Set();
      let defs = null;
      // A copied symbol can use another one, so the list of uses is read again after each round.
      for (let added = true; added;) {
        added = false;
        for (const use of clone.querySelectorAll('use')) {
          const ref = use.getAttribute('href') || use.getAttributeNS('http://www.w3.org/1999/xlink', 'href') || '';
          if (!ref.startsWith('#') || ref.length < 2) continue;
          const id = ref.slice(1);
          if (taken.has(id) || clone.querySelector(`#${CSS.escape(id)}`)) continue;
          taken.add(id);
          const target = typeof scope.getElementById === 'function' ? scope.getElementById(id) : null;
          if (!target || target === svg || target.contains(svg)) continue;
          if (!defs) {
            defs = doc.createElementNS(SVG_NS, 'defs');
            clone.insertBefore(defs, clone.firstChild);
          }
          defs.appendChild(target.cloneNode(true));
          added = true;
        }
      }
      if (!clone.hasAttribute('xmlns')) clone.setAttribute('xmlns', SVG_NS);
    } catch {
      // The markup as the page has it is still an answer.
    }
    return clone.outerHTML;
  };

  /**
   * An element's own text, and (when text and child elements are mixed) their order.
   * @param el the element
   * @param own its styles
   * @param ids element -> node id, for the elements returned
   */
  const content = (el, own, ids) => {
    const tag = el.localName;
    if (tag === 'select') {
      const chosen = Array.from(el.selectedOptions || []).map((option) => (option.textContent || '').replace(/\s+/g, ' ').trim()).filter(Boolean);
      return { text: chosen.join(', '), flow: null };
    }
    if (NO_CONTENT.has(tag)) return { text: '', flow: null };
    const pre = /^(pre|break-spaces)/.test(own['white-space']);
    const runs = [];
    let hasText = false;
    let hasNode = false;
    const visit = (parent, texts) => {
      for (const kid of flat(parent)) {
        if (kid.nodeType === 3) {
          if (!texts) continue;
          let text = kid.nodeValue || '';
          if (!pre) text = text.replace(/\s+/g, ' ');
          if (!text) continue;
          if (text.trim()) hasText = true;
          const last = runs[runs.length - 1];
          if (last && last.text !== undefined) last.text = pre ? last.text + text : (last.text + text).replace(/ {2,}/g, ' ');
          else runs.push({ text });
        } else if (kid.nodeType === 1) {
          const id = ids.get(kid);
          if (id !== undefined) {
            runs.push({ node: id });
            hasNode = true;
          } else if (lifted.has(kid)) {
            visit(kid, texts && lifted.get(kid) === true);
          }
        }
      }
    };
    visit(el, true);
    if (!hasText) return { text: '', flow: null };
    const joined = runs.map((run) => (run.text !== undefined ? run.text : '')).join('');
    return { text: pre ? joined : joined.replace(/ {2,}/g, ' ').trim(), flow: hasNode ? runs : null };
  };

  const rootRect = rootEl.getBoundingClientRect();
  try {
    walk(rootEl, -1, -rootRect.left, -rootRect.top, false);
    const initial = baselineOf('span', () => doc.createElement('span'));

    /** Every record down to `limit` deep as a node. */
    const build = (limit) => {
      const ids = new Map();
      let next = 0;
      for (const rec of recs) {
        rec.id = rec.depth <= limit ? next : -1;
        if (rec.id >= 0) {
          ids.set(rec.el, rec.id);
          next += 1;
        }
      }
      const nodes = [];
      const collapsed = [];
      for (const rec of recs) {
        if (rec.id < 0) continue;
        const el = rec.el;
        const above = rec.parent >= 0 ? recs[rec.parent] : null;
        if (!rec.own) rec.own = read(el);
        const node = { id: rec.id };
        if (above) node.parent = above.id;
        node.tag = el.localName;
        node.attrs = attrsOf(el);
        node.box = { x: round(rec.x), y: round(rec.y), w: round(rec.w), h: round(rec.h) };
        node.styles = emit(rec.own, baseline(el), above && !rec.framed ? above.own : null, initial, rec.framed);
        if (rec.svg) {
          node.text = svgText(el);
        } else if (rec.depth === limit && rec.kids > 0) {
          collapsed.push(rec.id);
          const text = typeof el.innerText === 'string' ? el.innerText : el.textContent || '';
          if (text.trim()) node.text = text;
        } else {
          const { text, flow } = content(el, rec.own, ids);
          if (text) node.text = text;
          if (flow) node.flow = flow;
        }
        nodes.push(node);
      }
      return { nodes, collapsed, omitted: recs.length - nodes.length };
    };

    const perDepth = [];
    for (const rec of recs) perDepth[rec.depth] = (perDepth[rec.depth] || 0) + 1;
    let limit = perDepth.length - 1;
    let total = 0;
    for (let depth = 0; depth < perDepth.length; depth += 1) {
      total += perDepth[depth] || 0;
      if (total > limits.maxNodes) {
        limit = Math.max(0, depth - 1);
        break;
      }
    }
    let built = build(limit);
    while (limit > 0 && JSON.stringify(built.nodes).length > limits.maxChars) {
      limit -= 1;
      built = build(limit);
    }
    return {
      url: location.href,
      title: doc.title,
      width: rootEl.clientWidth,
      height: Math.max(rootEl.scrollHeight, doc.body ? doc.body.scrollHeight : 0, Math.ceil(rootRect.height)),
      nodes: built.nodes,
      omitted: built.omitted,
      collapsed: built.collapsed,
    };
  } finally {
    if (scratchHost) scratchHost.remove();
  }
}

/**
 * The name of the framework component an element belongs to, or ''. React keeps its fiber on the
 * element, Vue its component instance; both are read, never called.
 *
 * `nearest` false: only when the element is the top element of a component (so a capture names
 * each component once). `nearest` true: the closest component around the element (for a pick).
 *
 * @param {Element} el
 * @param {boolean} nearest
 */
export function componentOf(el, nearest) {
  const named = (type) => {
    if (!type) return '';
    if (typeof type === 'function') return type.displayName || type.name || '';
    if (typeof type === 'object') return type.displayName || named(type.render) || named(type.type) || '';
    return '';
  };
  const fromFile = (file) => (typeof file === 'string' ? (file.split('/').pop() || '').replace(/\.\w+$/, '') : '');
  const vueName = (type) => (type ? type.name || type.__name || fromFile(type.__file) : '');
  try {
    for (let node = el; node; node = nearest ? node.parentElement : null) {
      const key = Object.keys(node).find((name) => name.startsWith('__reactFiber$') || name.startsWith('__reactInternalInstance$'));
      if (key) {
        for (let fiber = node[key] ? node[key].return : null; fiber; fiber = fiber.return) {
          // A fiber whose type is a tag name is another element: this one is not a component's top.
          if (typeof fiber.type === 'string') {
            if (nearest) continue;
            break;
          }
          const name = named(fiber.type);
          if (typeof name === 'string' && name) return name;
        }
        if (nearest) return '';
      }
      const instance = node.__vueParentComponent;
      if (instance) {
        if (nearest) {
          for (let at = instance; at; at = at.parent) {
            const name = vueName(at.type);
            if (typeof name === 'string' && name) return name;
          }
          return '';
        }
        if (instance.subTree && instance.subTree.el === node) {
          const name = vueName(instance.type);
          if (typeof name === 'string' && name) return name;
        }
      }
      const vm = node.__vue__;
      if (vm && vm.$options) {
        const name = vm.$options.name || vm.$options._componentTag;
        if (typeof name === 'string' && name) return name;
      }
    }
  } catch {
    // A page that guards these properties has no component names to give.
  }
  return '';
}

/**
 * The component around the element a selector names (for `browser.picked`).
 * @param {string} selector
 * @param {(el: Element, nearest: boolean) => string} componentOf
 */
export function componentAt(selector, componentOf) {
  let el = null;
  try {
    el = document.querySelector(selector);
  } catch {
    el = null;
  }
  return el ? componentOf(el, true) : '';
}

/**
 * `browser.measure`: every element that carries `attr`, with its box, text and comparison styles,
 * then the parts that overflow and the sibling parts that overlap. Open shadow roots are read;
 * frames are not.
 * @param {string} attr
 */
export async function measurePage(attr) {
  const doc = document;
  const rootEl = doc.documentElement;
  if (!rootEl) return null;
  const STYLES = ['color', 'background-color', 'font-size', 'font-weight', 'font-family', 'line-height', 'letter-spacing',
    'text-align', 'border-radius', 'border-top-width', 'border-color', 'padding-top', 'padding-right', 'padding-bottom',
    'padding-left', 'margin-top', 'margin-right', 'margin-bottom', 'margin-left', 'gap', 'opacity', 'display',
    'flex-direction', 'justify-content', 'align-items'];

  // Text is measured in the fonts the page asked for. A font that never arrives must not hold the
  // answer back, so the wait ends after five seconds and the result says so (`fonts_ready`).
  const after = (ms, value) => new Promise((resolve) => { setTimeout(() => resolve(value), ms); });
  const fontsReady = doc.fonts && doc.fonts.ready ? await Promise.race([doc.fonts.ready.then(() => true, () => false), after(5000, false)]) : true;
  // Two animation frames let a layout that was just started settle. A tab that is not shown gets
  // no frames, so each one is also ended by a timer.
  const frame = () => new Promise((resolve) => {
    requestAnimationFrame(() => resolve(undefined));
    setTimeout(() => resolve(undefined), 250);
  });
  await frame();
  await frame();

  const half = (value) => Math.round(value * 2) / 2;
  const squash = (text) => (text || '').replace(/\s+/g, ' ').trim();
  const found = [];
  const collect = (root) => {
    for (const el of root.querySelectorAll('*')) {
      if (el.hasAttribute(attr)) found.push(el);
      if (el.shadowRoot) collect(el.shadowRoot);
    }
  };
  collect(doc);
  const indexOf = new Map();
  found.forEach((el, index) => indexOf.set(el, index));
  /** The nearest part above an element, through shadow roots. */
  const partAbove = (el) => {
    for (let node = el; node;) {
      const root = node.parentNode;
      node = node.parentElement || (root && root.host ? root.host : null);
      if (node && indexOf.has(node)) return indexOf.get(node);
    }
    return -1;
  };

  const rootRect = rootEl.getBoundingClientRect();
  const width = rootEl.clientWidth;
  const height = Math.max(rootEl.scrollHeight, Math.ceil(rootRect.height));
  const scrolls = (value) => value === 'auto' || value === 'scroll';
  const items = found.map((el) => {
    const cs = getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    const drawn = el.getClientRects().length > 0;
    return {
      el, cs, drawn, above: partAbove(el), hasPart: false, part: el.getAttribute(attr) || '',
      x: drawn ? rect.left - rootRect.left : 0, y: drawn ? rect.top - rootRect.top : 0, w: drawn ? rect.width : 0, h: drawn ? rect.height : 0,
    };
  });
  for (const item of items) if (item.above >= 0) items[item.above].hasPart = true;

  const parts = [];
  const overflow = [];
  for (const item of items) {
    const { el, cs } = item;
    const styles = {};
    for (const prop of STYLES) styles[prop] = cs.getPropertyValue(prop);
    const entry = { part: item.part, box: { x: half(item.x), y: half(item.y), w: half(item.w), h: half(item.h) }, styles };
    if (item.above >= 0) entry.parent = items[item.above].part;
    if (!item.hasPart) {
      const tag = el.localName;
      const field = tag === 'textarea' || (tag === 'input' && el.type !== 'password' && el.type !== 'hidden' && el.type !== 'file');
      entry.text = squash(field && typeof el.value === 'string' ? el.value : el.textContent);
    }
    parts.push(entry);
    if (!item.drawn) continue;
    // The page's own scrolling is not an overflow, and a box made to scroll holds more by design.
    const holds = el !== rootEl && el !== doc.body && el.clientWidth > 0 && el.clientHeight > 0;
    const spills = holds && ((el.scrollWidth - el.clientWidth > 1 && !scrolls(cs.overflowX)) || (el.scrollHeight - el.clientHeight > 1 && !scrolls(cs.overflowY)));
    const sticksOut = item.x < -1 || item.x + item.w > width + 1;
    if ((spills || sticksOut) && !overflow.includes(item.part)) overflow.push(item.part);
  }

  // Overlap: parts under the same part, both in the normal flow, whose boxes share more than
  // 1 px each way. Sorted by top edge, so a part is only compared with those that start before
  // it ends.
  const groups = new Map();
  items.forEach((item, index) => {
    if (!item.drawn || item.w <= 0 || item.h <= 0 || item.cs.position === 'absolute' || item.cs.position === 'fixed') return;
    const group = groups.get(item.above);
    if (group) group.push(index);
    else groups.set(item.above, [index]);
  });
  const pairs = [];
  for (const group of groups.values()) {
    group.sort((a, b) => items[a].y - items[b].y || a - b);
    for (let i = 0; i < group.length; i += 1) {
      const first = items[group[i]];
      for (let j = i + 1; j < group.length; j += 1) {
        const second = items[group[j]];
        if (second.y >= first.y + first.h - 1) break;
        const across = Math.min(first.x + first.w, second.x + second.w) - Math.max(first.x, second.x);
        const down = Math.min(first.y + first.h, second.y + second.h) - Math.max(first.y, second.y);
        if (across > 1 && down > 1) pairs.push([Math.min(group[i], group[j]), Math.max(group[i], group[j])]);
      }
    }
  }
  pairs.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  return { width, height, parts, overflow, overlap: pairs.map(([a, b]) => [items[a].part, items[b].part]), fonts_ready: fontsReady };
}

/**
 * `browser.pick`: the element picker. It runs in an isolated world of the page (its own
 * JavaScript globals, the same DOM), so the page's scripts can neither see its state nor call the
 * binding that reports a pick.
 *
 * Why an injected picker and not CDP `Overlay.setInspectMode`: the overlay is drawn by DevTools'
 * own inspector, with its look and its tooltip, it belongs to whichever DevTools client asked
 * last (a person who opens DevTools on the tab takes it away), and whether it draws at all in a
 * `WebContentsView` that has no DevTools window is not something this module controls. This
 * picker is a few elements in a closed shadow root: the page's styles do not reach them and the
 * page's scripts cannot look inside.
 *
 * A layer over the whole viewport takes the pointer, so nothing under it is pressed while
 * picking, frames included; the element under the pointer is found with `elementsFromPoint`. A
 * frame is picked as one element, and so is a component with a shadow root.
 *
 * Turning it on twice is the same as once. Returns whether the picker is on.
 *
 * @param {boolean} on
 * @param {string} binding name of the function that takes the pick as JSON text
 */
export function pagePicker(on, binding) {
  const KEY = '__cortexPicker';
  const running = globalThis[KEY];
  if (!on) {
    if (running) running.stop();
    return false;
  }
  if (running) return true;
  const doc = document;
  const rootEl = doc.documentElement;
  if (!rootEl) return false;

  const host = doc.createElement('div');
  host.setAttribute('data-cortex-picker', '');
  host.style.cssText = 'all:initial!important;position:fixed!important;top:0!important;left:0!important;right:auto!important;bottom:auto!important;'
    + 'width:100vw!important;height:100vh!important;margin:0!important;padding:0!important;border:0!important;background:transparent!important;'
    + 'overflow:visible!important;pointer-events:auto!important;cursor:crosshair!important;z-index:2147483647!important;display:block!important';
  const shadow = host.attachShadow({ mode: 'closed' });
  const outline = doc.createElement('div');
  outline.style.cssText = 'position:fixed;box-sizing:border-box;border:1px solid #1f6feb;background:rgba(31,111,235,0.12);pointer-events:none;display:none';
  const label = doc.createElement('div');
  label.style.cssText = 'position:fixed;font:11px/16px system-ui,sans-serif;color:#fff;background:#1f6feb;padding:0 4px;white-space:nowrap;pointer-events:none;display:none';
  shadow.append(outline, label);
  rootEl.appendChild(host);
  try {
    // The top layer, above anything the page stacks with z-index.
    host.popover = 'manual';
    host.showPopover();
  } catch {
    // Without the top layer the z-index above still puts it over ordinary content.
  }

  /** @type {Element | null} */
  let current = null;
  const under = (event) => doc.elementsFromPoint(event.clientX, event.clientY).find((el) => el !== host) || null;
  const draw = () => {
    if (!current || !current.isConnected) {
      outline.style.display = 'none';
      label.style.display = 'none';
      return;
    }
    const rect = current.getBoundingClientRect();
    outline.style.display = 'block';
    outline.style.left = `${rect.left}px`;
    outline.style.top = `${rect.top}px`;
    outline.style.width = `${rect.width}px`;
    outline.style.height = `${rect.height}px`;
    label.textContent = `${current.localName} ${Math.round(rect.width)} × ${Math.round(rect.height)}`;
    label.style.display = 'block';
    label.style.left = `${Math.max(0, rect.left)}px`;
    label.style.top = `${rect.top >= 16 ? rect.top - 16 : Math.max(0, Math.min(rect.bottom, window.innerHeight - 16))}px`;
  };

  const only = (selector, el) => {
    try {
      const all = doc.querySelectorAll(selector);
      return all.length === 1 && all[0] === el;
    } catch {
      return false;
    }
  };
  /** A selector that names the element by itself: its id, a test id, or its part id. */
  const anchor = (el) => {
    const id = el.getAttribute('id');
    // Ids a framework generates per render (`:r1:`, long numbers) do not survive a reload.
    if (id && !/^[:«]|\d{5,}/.test(id) && only(`#${CSS.escape(id)}`, el)) return `#${CSS.escape(id)}`;
    for (const name of ['data-testid', 'data-test-id', 'data-test', 'data-qa', 'data-cy', 'data-cx']) {
      const value = el.getAttribute(name);
      if (value && only(`[${name}="${CSS.escape(value)}"]`, el)) return `[${name}="${CSS.escape(value)}"]`;
    }
    return '';
  };
  const step = (el) => {
    const tag = CSS.escape(el.localName);
    const parent = el.parentElement;
    if (!parent) return tag;
    let count = 0;
    let place = 0;
    for (const sibling of parent.children) {
      if (sibling.localName !== el.localName) continue;
      count += 1;
      if (sibling === el) place = count;
    }
    return count > 1 ? `${tag}:nth-of-type(${place})` : tag;
  };
  /** The element's own anchor, else the path of child steps down from the nearest anchored element above. */
  const selectorOf = (el) => {
    if (el === rootEl) return 'html';
    const steps = [];
    for (let node = el; node && node !== rootEl; node = node.parentElement) {
      const named = anchor(node);
      if (named) return [named, ...steps].join(' > ');
      steps.unshift(step(node));
    }
    return ['html', ...steps].join(' > ');
  };
  /** The element's rendered text; for a large container only the text directly in it. */
  const textOf = (el) => {
    const squash = (text) => (text || '').replace(/\s+/g, ' ').trim();
    if (el.querySelectorAll('*').length <= 40) return squash(typeof el.innerText === 'string' ? el.innerText : el.textContent);
    let own = '';
    for (const kid of el.childNodes) if (kid.nodeType === 3) own += kid.nodeValue || '';
    return squash(own);
  };

  const send = (payload) => {
    try {
      globalThis[binding](JSON.stringify(payload));
    } catch {
      // The host stopped listening; there is no one to tell.
    }
  };
  const swallow = (event) => {
    if (event.cancelable) event.preventDefault();
    event.stopImmediatePropagation();
  };
  const onMove = (event) => {
    event.stopImmediatePropagation();
    current = under(event) || current;
    draw();
  };
  const onClick = (event) => {
    swallow(event);
    const el = under(event) || current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const origin = rootEl.getBoundingClientRect();
    const half = (value) => Math.round(value * 2) / 2;
    const picked = {
      selector: selectorOf(el), tag: el.localName, text: textOf(el),
      box: { x: half(rect.left - origin.left), y: half(rect.top - origin.top), w: half(rect.width), h: half(rect.height) },
    };
    stop();
    send(picked);
  };
  const onKey = (event) => {
    if (event.key !== 'Escape') return;
    swallow(event);
    stop();
    send({ cancel: true });
  };
  const onPointer = (event) => event.stopImmediatePropagation();
  const capture = { capture: true };
  const SWALLOWED = ['mousedown', 'mouseup', 'dblclick', 'auxclick', 'contextmenu'];
  const STOPPED = ['pointerdown', 'pointerup', 'pointermove', 'mouseover', 'mouseout'];
  function stop() {
    window.removeEventListener('mousemove', onMove, capture);
    window.removeEventListener('click', onClick, capture);
    window.removeEventListener('keydown', onKey, capture);
    window.removeEventListener('scroll', draw, capture);
    window.removeEventListener('resize', draw, capture);
    for (const type of SWALLOWED) window.removeEventListener(type, swallow, capture);
    for (const type of STOPPED) window.removeEventListener(type, onPointer, capture);
    host.remove();
    delete globalThis[KEY];
  }
  window.addEventListener('mousemove', onMove, capture);
  window.addEventListener('click', onClick, capture);
  window.addEventListener('keydown', onKey, capture);
  window.addEventListener('scroll', draw, capture);
  window.addEventListener('resize', draw, capture);
  for (const type of SWALLOWED) window.addEventListener(type, swallow, capture);
  for (const type of STOPPED) window.addEventListener(type, onPointer, capture);
  globalThis[KEY] = { stop };
  return true;
}
