// Shows a Cambrian document in a browser that is not Cambrian.
//
// The document is read by Cambrian's own reader, built as WebAssembly
// (cambrian.wasm, from web/src/lib.rs). It answers with the changes that
// build the page, the same ones the browser's own renderer is given, and
// this script makes HTML elements of them: a node is an element, its style
// is CSS, and a surface is a canvas. A live page's presses and typing are
// posted to its server as the browser posts them.
//
// What it does not do is in docs/other-browsers.md. In short: apps do not
// run here yet, and layout is the web browser's, so it can differ in detail.

const here = new URL('.', import.meta.url);
let reader; // The compiled module, fetched once.

/// Shows the document at `address` in `container`.
export async function show(address, container) {
  reader ??= WebAssembly.compileStreaming(fetch(new URL('cambrian.wasm', here)));
  const page = new Page(await reader, new URL(address, location.href), container);
  await page.run();
  return page;
}

const KINDS = { Click: 0, TextChanged: 1 };

class Page {
  constructor(module, url, container) {
    this.module = module;
    this.url = url;
    this.container = container;
  }

  /// Fetches the document and shows it as it arrives. A live page is asked
  /// for again when its server goes.
  async run() {
    for (;;) {
      const live = await this.once().catch((error) => {
        this.notice(`This page could not be shown: ${error.message ?? error}`);
        return this.live;
      });
      if (!live) return;
      await new Promise((done) => setTimeout(done, 1000));
    }
  }

  async once() {
    this.wasm = (await WebAssembly.instantiate(this.module, {})).exports;
    this.nodes = new Map();
    this.listens = new Map();
    this.styles = new Map();
    this.fields = [];
    this.events = null;
    this.live = false;
    this.posts = Promise.resolve();

    const response = await fetch(this.url, { headers: { accept: DOCUMENT_TYPES } });
    if (!response.ok) throw new Error(`the server answered ${response.status}`);
    const type = (response.headers.get('content-type') ?? '').split(';')[0].trim();
    if (type === 'application/wasm') {
      this.reset();
      this.notice('This address is an app. Apps run in the Cambrian browser; this page cannot run one yet.');
      return false;
    }
    this.wasm.cambrian_begin(type === 'application/vnd.browser.document-stream' ? 1 : 0);

    let first = true;
    const body = response.body.getReader();
    for (;;) {
      const { value, done } = await body.read();
      if (done) break;
      const at = this.wasm.cambrian_alloc(value.length);
      new Uint8Array(this.wasm.memory.buffer, at, value.length).set(value);
      this.wasm.cambrian_feed(at, value.length);
      const answer = this.answer();
      // The page before stays until there is something to put in its place.
      if (first && (answer.error || answer.batches.length)) {
        this.reset();
        first = false;
      }
      if (!this.take(answer)) return false;
    }
    this.wasm.cambrian_end();
    if (first) this.reset();
    this.take(this.answer());
    return this.live;
  }

  answer() {
    const { memory, cambrian_answer, cambrian_answer_length } = this.wasm;
    const bytes = new Uint8Array(memory.buffer, cambrian_answer(), cambrian_answer_length());
    return JSON.parse(new TextDecoder().decode(bytes));
  }

  /// Applies what the reader answered. False if the document is at fault.
  take(answer) {
    if (answer.error) {
      this.notice(`This document cannot be shown: ${answer.error}`);
      return false;
    }
    this.events = answer.events;
    this.live = answer.live;
    this.fields = answer.fields;
    for (const batch of answer.batches) for (const change of batch) this.apply(change);
    if ((answer.app || answer.islands.length) && !this.saidApps) {
      this.saidApps = true;
      this.notice('Part of this page is an app. Apps run in the Cambrian browser; here the page is shown without them.');
    }
    return true;
  }

  reset() {
    this.saidApps = false;
    this.root = document.createElement('div');
    this.root.className = 'cambrian-root cambrian-down';
    this.sheet = document.createElement('div');
    this.sheet.hidden = true;
    this.container.replaceChildren(this.sheet, this.root);
    this.nodes.set(0, this.root);
    this.root.addEventListener('click', (event) => this.clicked(event));
    this.root.addEventListener('input', (event) => this.typed(event));
  }

  notice(text) {
    const notice = document.createElement('div');
    notice.className = 'cambrian-notice';
    notice.textContent = text;
    this.container.prepend(notice);
  }

  apply(change) {
    const [[what, it]] = Object.entries(change);
    const node = this.nodes.get(it.id ?? it.child);
    switch (what) {
      case 'CreateNode':
        return this.create(it.id, it.kind);
      case 'SetText':
        if (!node) return;
        if (node.tagName === 'INPUT') {
          if (node.value !== it.text) node.value = it.text;
        } else node.textContent = it.text;
        return;
      case 'SetStyle':
        this.look(it.id).base = it.style;
        return this.restyle(it.id);
      case 'SetStateStyle':
        this.look(it.id)[it.state] = it.style;
        return this.restyle(it.id);
      case 'SetSemantics':
        return node && semantics(node, it.semantics);
      case 'SetDrawing':
        return node && draw(node, it.commands);
      case 'SetLink':
        if (!node) return;
        if (it.url == null) delete node.dataset.link;
        else node.dataset.link = it.url;
        return;
      case 'AppendChild':
        return node && this.nodes.get(it.parent)?.append(node);
      case 'InsertBefore':
        return node && this.nodes.get(it.parent)?.insertBefore(node, this.nodes.get(it.before) ?? null);
      case 'Remove':
        return this.remove(it.id);
      case 'Listen':
        return this.listening(it.id).add(it.kind);
      case 'Unlisten':
        return this.listening(it.id).delete(it.kind);
    }
  }

  create(id, kind) {
    const tag = { TextInput: 'input', Surface: 'canvas' }[kind] ?? 'div';
    const node = document.createElement(tag);
    node.dataset.n = id;
    node.className = `cambrian-${kind.toLowerCase()}`;
    if (kind === 'Scroll') node.classList.add('cambrian-down');
    if (kind === 'Surface') new ResizeObserver(() => draw(node, node.commands ?? [])).observe(node);
    this.nodes.set(id, node);
  }

  remove(id) {
    const node = this.nodes.get(id);
    if (!node) return;
    // What was inside it goes with it.
    for (const inside of [node, ...node.querySelectorAll('[data-n]')]) {
      const gone = Number(inside.dataset.n);
      this.nodes.delete(gone);
      this.listens.delete(gone);
      this.styles.get(gone)?.rules?.remove();
      this.styles.delete(gone);
    }
    node.remove();
  }

  look(id) {
    if (!this.styles.has(id)) this.styles.set(id, { base: [] });
    return this.styles.get(id);
  }

  listening(id) {
    if (!this.listens.has(id)) this.listens.set(id, new Set());
    return this.listens.get(id);
  }

  /// Writes a node's style as CSS rules of its own.
  restyle(id) {
    const look = this.look(id);
    const node = this.nodes.get(id);
    const at = `.cambrian-root [data-n="${id}"]`;
    const extra = [];
    let text = `${at}{${css(look.base, id, extra)}}`;
    for (const [state, pseudo] of [['Hover', ':hover'], ['Focus', ':focus'], ['Active', ':active']]) {
      if (look[state]?.length) text += `${at}${pseudo}{${css(look[state], id, [])}}`;
    }
    look.rules ??= this.sheet.appendChild(document.createElement('style'));
    look.rules.textContent = text + extra.join('');
    // Children of a scroller that lays out downwards keep their height.
    if (node?.classList.contains('cambrian-scroll')) {
      const across = look.base.some((prop) => prop.Direction === 'Row');
      node.classList.toggle('cambrian-down', !across);
    }
  }

  /// A press: a link is followed, and a live page's server is told.
  clicked(event) {
    for (let node = event.target; node && node !== this.root; node = node.parentElement) {
      const id = Number(node.dataset?.n);
      if (this.listens.get(id)?.has('Click') && this.post(id, KINDS.Click, () => ({ fields: this.typedIn() }), 'click')) return;
      if (node.dataset?.link != null) {
        const to = new URL(node.dataset.link, this.url);
        if (to.protocol === 'http:' || to.protocol === 'https:') location.href = to.href;
        return;
      }
    }
  }

  typed(event) {
    const id = Number(event.target.dataset?.n);
    if (this.listens.get(id)?.has('TextChanged')) {
      this.post(id, KINDS.TextChanged, () => ({ text: event.target.value }), 'text-changed');
    }
  }

  typedIn() {
    const fields = {};
    for (const [name, id] of this.fields) fields[name] = this.nodes.get(id)?.value ?? '';
    return fields;
  }

  /// Posts an event as the browser does, one at a time and in order.
  post(id, kind, rest, name) {
    if (!this.events) return false;
    this.wasm.cambrian_told(id, kind);
    const who = this.answer();
    if (who === null) return false;
    const body = JSON.stringify({ node: who, event: name, ...rest() });
    const to = new URL(this.events, this.url);
    this.posts = this.posts
      .then(() => fetch(to, { method: 'POST', headers: { 'content-type': 'application/json' }, body }))
      .catch(() => {});
    return true;
  }
}

const DOCUMENT_TYPES = 'text/vnd.browser.document, application/vnd.browser.document-stream, application/wasm';

const colour = (c) => `rgb(${c.r} ${c.g} ${c.b} / ${c.a / 255})`;
const px = (value) => `${value}px`;
const length = (l) => (l === 'Auto' ? 'auto' : 'Px' in l ? px(l.Px) : `${l.Fraction * 100}%`);
const edges = (e) => `${e.top}px ${e.right}px ${e.bottom}px ${e.left}px`;
const ALIGN = { Start: 'flex-start', Center: 'center', End: 'flex-end', Stretch: 'stretch' };
const JUSTIFY = { ...ALIGN, SpaceBetween: 'space-between', SpaceAround: 'space-around' };
const TEXT_ALIGN = { Start: 'left', Center: 'center', End: 'right' };
const SIZES = { Width: 'width', Height: 'height', MinWidth: 'min-width', MinHeight: 'min-height', MaxWidth: 'max-width', MaxHeight: 'max-height' };

/// A list of style properties as CSS declarations. Rules that stand beside
/// the node's own (its keyframes) are added to `extra`.
function css(style, id, extra) {
  const out = [];
  let offsetX = null;
  let offsetY = null;
  let rotate = null;
  const animations = [];
  for (const prop of style) {
    const [[name, value]] = Object.entries(prop);
    switch (name) {
      case 'Direction': out.push(`flex-direction:${value === 'Row' ? 'row' : 'column'}`); break;
      case 'Wrap': out.push(`flex-wrap:${value ? 'wrap' : 'nowrap'}`); break;
      case 'Justify': out.push(`justify-content:${JUSTIFY[value]}`); break;
      case 'AlignItems': out.push(`align-items:${ALIGN[value]}`); break;
      case 'Gap': out.push(`gap:${px(value)}`); break;
      case 'Grow': out.push(`flex-grow:${value}`); break;
      case 'Shrink': out.push(`flex-shrink:${value}`); break;
      case 'Padding': out.push(`padding:${edges(value)}`); break;
      case 'Margin': out.push(`margin:${edges(value)}`); break;
      case 'Background': out.push(`background-color:${colour(value)}`); break;
      case 'BorderWidth': out.push(`border-width:${px(value)}`); break;
      case 'BorderColor': out.push(`border-color:${colour(value)}`); break;
      case 'CornerRadius': out.push(`border-radius:${px(value)}`); break;
      case 'Opacity': out.push(`opacity:${value}`); break;
      case 'Cursor': out.push(`cursor:${value.toLowerCase()}`); break;
      case 'TextColor': out.push(`color:${colour(value)}`); break;
      case 'TextSize': out.push(`font-size:${px(value)}`); break;
      case 'TextWeight': out.push(`font-weight:${value}`); break;
      case 'TextAlign': out.push(`text-align:${TEXT_ALIGN[value]}`); break;
      case 'Clip': out.push(`overflow:${value ? 'hidden' : 'visible'}`); break;
      case 'Transition': out.push(`transition:all ${value}ms ease-out`); break;
      case 'Appear': animations.push(`cambrian-appear ${value}ms ease-out both`); break;
      case 'OffsetX': offsetX = value; break;
      case 'OffsetY': offsetY = value; break;
      case 'Rotate': rotate = value; break;
      case 'Animation': animations.push(animation(value, id, extra)); break;
      default:
        if (name in SIZES) out.push(`${SIZES[name]}:${length(value)}`);
    }
  }
  if (offsetX !== null || offsetY !== null) out.push(`left:${px(offsetX ?? 0)};top:${px(offsetY ?? 0)}`);
  if (rotate !== null) out.push(`rotate:${rotate}deg`);
  if (animations.length) out.push(`animation:${animations.join(',')}`);
  return out.join(';');
}

/// An animation's frames as a @keyframes rule, and how it is run.
function animation(value, id, extra) {
  const frames = value.frames.map((frame) => {
    const to = [];
    const set = (key, text) => frame[key] != null && to.push(text(frame[key]));
    set('background', (v) => `background-color:${colour(v)}`);
    set('border_color', (v) => `border-color:${colour(v)}`);
    set('text_color', (v) => `color:${colour(v)}`);
    set('opacity', (v) => `opacity:${v}`);
    set('corner_radius', (v) => `border-radius:${px(v)}`);
    set('border_width', (v) => `border-width:${px(v)}`);
    set('offset_x', (v) => `left:${px(v)}`);
    set('offset_y', (v) => `top:${px(v)}`);
    set('width', (v) => `width:${px(v)}`);
    set('height', (v) => `height:${px(v)}`);
    set('rotate', (v) => `rotate:${v}deg`);
    return `${frame.at * 100}%{${to.join(';')}}`;
  });
  extra.push(`@keyframes cambrian-run-${id}{${frames.join('')}}`);
  const times = value.repeat === 0 ? 'infinite' : value.repeat;
  return `cambrian-run-${id} ${value.duration}ms linear ${times} ${value.alternate ? 'alternate' : 'normal'} both`;
}

const ROLES = { Button: 'button', Heading: 'heading', Label: null, Link: 'link', List: 'list', ListItem: 'listitem', Group: 'group', Image: 'img' };

function semantics(node, { role, label }) {
  const name = ROLES[role];
  if (name) node.setAttribute('role', name);
  else node.removeAttribute('role');
  if (role === 'Heading') node.setAttribute('aria-level', '2');
  if (role === 'Button') node.tabIndex = 0;
  if (label == null) node.removeAttribute('aria-label');
  else node.setAttribute('aria-label', label);
}

/// Draws a surface's commands on its canvas, in the surface's own units.
function draw(canvas, commands) {
  canvas.commands = commands;
  const scale = window.devicePixelRatio || 1;
  const { width, height } = canvas.getBoundingClientRect();
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  const to = canvas.getContext('2d');
  to.scale(scale, scale);
  for (const command of commands) {
    const [[kind, it]] = Object.entries(command);
    if (kind === 'Rectangle') {
      to.beginPath();
      to.roundRect(it.origin.x, it.origin.y, it.size.width, it.size.height, it.corner_radius);
      if (it.fill) { to.fillStyle = colour(it.fill); to.fill(); }
      if (it.border) { to.lineWidth = it.border[0]; to.strokeStyle = colour(it.border[1]); to.stroke(); }
    } else if (kind === 'FillPath') {
      trace(to, it.segments);
      to.fillStyle = colour(it.color);
      to.fill();
    } else if (kind === 'StrokePath') {
      trace(to, it.segments);
      to.lineWidth = it.width;
      to.lineCap = to.lineJoin = 'round';
      to.strokeStyle = colour(it.color);
      to.stroke();
    } else if (kind === 'Text') {
      to.font = `${it.weight} ${it.size}px system-ui, sans-serif`;
      to.textBaseline = 'top';
      to.fillStyle = colour(it.color);
      to.fillText(it.text, it.origin.x, it.origin.y);
    }
  }
}

function trace(to, segments) {
  to.beginPath();
  for (const segment of segments) {
    if (segment === 'Close') { to.closePath(); continue; }
    const [[kind, p]] = Object.entries(segment);
    if (kind === 'MoveTo') to.moveTo(p.x, p.y);
    else if (kind === 'LineTo') to.lineTo(p.x, p.y);
    else if (kind === 'QuadTo') to.quadraticCurveTo(p[0].x, p[0].y, p[1].x, p[1].y);
    else if (kind === 'CubicTo') to.bezierCurveTo(p[0].x, p[0].y, p[1].x, p[1].y, p[2].x, p[2].y);
  }
}
