// Cambrian's developer tools for other browsers: the Tree, the Console,
// the Network and the History of a page shown by cambrian.js.
//
// Nothing about the page is worked out here. The tree, each console line
// and each moment of the history are kept by Cambrian's own core
// (cambrian.wasm), by the same code the browser's tools use; this asks it
// and draws the answers. It is fetched only when the tools are opened.

const ASK = { tree: 0, node: 1, console: 2, history: 3, network: 5, request: 6 };
const PANES = ['tree', 'console', 'network', 'history'];

export function open(page, container) {
  return new Tools(page, container);
}

function make(tag, name, text) {
  const made = document.createElement(tag);
  if (name) made.className = name;
  if (text != null) made.textContent = text;
  return made;
}

function size(bytes) {
  if (!bytes) return '';
  return bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} kB`;
}

function clock(seconds) {
  return `${seconds.toFixed(2)}s`;
}

class Tools {
  constructor(page, container) {
    this.page = page;
    this.pane = 'tree';
    this.chosen = null; // The node looked at in the tree.
    this.asked = null; // The request looked at in the network pane.
    this.shown = null; // The commit the page is shown at, if not the latest.

    const link = document.createElement('link');
    link.rel = 'stylesheet';
    link.href = new URL('cambrian-tools.css', import.meta.url);
    document.head.append(link);

    this.panel = make('section', 'cambrian-tools');
    this.panel.hidden = true;
    this.panel.setAttribute('aria-label', 'Developer tools');
    const bar = make('div', 'cambrian-tools-bar');
    bar.setAttribute('role', 'tablist');
    this.tabs = new Map();
    for (const pane of PANES) {
      const tab = make('button', 'cambrian-tools-tab', pane[0].toUpperCase() + pane.slice(1));
      tab.setAttribute('role', 'tab');
      tab.addEventListener('click', () => this.show(pane));
      this.tabs.set(pane, tab);
      bar.append(tab);
    }
    this.status = make('span', 'cambrian-tools-status');
    const close = make('button', 'cambrian-tools-close', 'Close');
    close.addEventListener('click', () => this.toggle());
    bar.append(this.status, close);
    this.body = make('div', 'cambrian-tools-body');
    this.panel.append(bar, this.body);
    container.append(this.panel);

    this.outline = make('div', 'cambrian-tools-outline');
    this.outline.hidden = true;
    document.body.append(this.outline);

    // Drawn again at most once a frame, however fast the page changes.
    page.watch(() => {
      if (this.panel.hidden || this.waiting) return;
      this.waiting = requestAnimationFrame(() => {
        this.waiting = 0;
        this.draw();
      });
    });
  }

  /// Opens the tools, at `pane` if one is named, or closes them.
  toggle(pane) {
    const opening = this.panel.hidden;
    this.panel.hidden = !opening;
    if (!opening) {
      this.point(null);
      this.page.showAt(null);
      this.shown = null;
      return;
    }
    this.show(PANES.includes(pane) ? pane : this.pane);
  }

  show(pane) {
    this.pane = pane;
    for (const [name, tab] of this.tabs) tab.setAttribute('aria-selected', String(name === pane));
    this.draw();
    // The outline belongs to the tree.
    this.point(pane === 'tree' ? this.chosen : null);
  }

  draw() {
    const kept = this.body.firstElementChild?.scrollTop ?? 0;
    const atEnd = this.atEnd();
    // What is read beside the list stays where it was read to, and an
    // answer still arriving is followed if its end was in view.
    const side = this.body.querySelector('.cambrian-tools-side');
    const read = side?.scrollTop ?? 0;
    const following = side && side.dataset.arriving && side.scrollTop + side.clientHeight >= side.scrollHeight - 4;
    const same = side?.dataset.about;
    this.body.replaceChildren();
    this[this.pane]();
    const beside = this.body.querySelector('.cambrian-tools-side');
    if (beside && beside.dataset.about === same) beside.scrollTop = following ? beside.scrollHeight : read;
    const list = this.body.firstElementChild;
    if (list) list.scrollTop = (this.pane === 'console' || this.pane === 'history') && atEnd ? list.scrollHeight : kept;
    this.status.textContent = this.shown == null ? '' : `Showing the page after commit ${this.shown}`;
  }

  atEnd() {
    const list = this.body.firstElementChild;
    return !list || list.scrollTop + list.clientHeight >= list.scrollHeight - 4;
  }

  tree() {
    const rows = this.page.ask(ASK.tree) ?? [];
    const list = make('div', 'cambrian-tools-list');
    list.setAttribute('role', 'tree');
    if (!rows.length) list.append(make('p', 'cambrian-tools-empty', 'The page has no nodes yet.'));
    for (const row of rows) {
      const line = make('button', 'cambrian-tools-row');
      line.setAttribute('role', 'treeitem');
      line.style.paddingInlineStart = `${8 + row.depth * 16}px`;
      if (row.id === this.chosen) line.setAttribute('aria-selected', 'true');
      line.append(make('span', 'cambrian-tools-kind', row.kind), make('span', 'cambrian-tools-faint', `#${row.id}`));
      if (row.role) line.append(make('span', 'cambrian-tools-mark', row.role));
      if (row.text) line.append(make('span', 'cambrian-tools-text', row.text));
      line.addEventListener('mouseenter', () => this.point(row.id));
      line.addEventListener('mouseleave', () => this.point(this.chosen));
      line.addEventListener('focus', () => this.point(row.id));
      line.addEventListener('click', () => {
        this.chosen = row.id;
        this.draw();
        this.point(row.id);
      });
      list.append(line);
    }
    this.body.append(list, this.about());
  }

  /// What is known of the chosen node, beside the tree.
  about() {
    const side = make('div', 'cambrian-tools-side');
    const node = this.chosen == null ? null : this.page.ask(ASK.node, this.chosen);
    side.dataset.about = `node ${this.chosen}`;
    if (!node) {
      side.append(make('p', 'cambrian-tools-empty', 'Choose a node to see its style and what changed it.'));
      return side;
    }
    side.append(make('h3', null, `${node.kind} #${node.id}`));
    const facts = make('dl');
    const fact = (name, value) => {
      if (value == null || value === '' || (Array.isArray(value) && !value.length)) return;
      const shown = Array.isArray(value) ? value.join('\n') : String(value);
      facts.append(make('dt', null, name), make('dd', null, shown));
    };
    fact('text', node.text);
    fact('role', node.role);
    fact('label', node.label);
    fact('link', node.link);
    fact('style', node.style);
    fact('hover', node.hover);
    fact('focus', node.focus);
    fact('active', node.active);
    fact('listens for', node.listens.join(', '));
    fact('drawing', node.drawing ? `${node.drawing} commands` : null);
    fact('children', node.children || null);
    side.append(facts);
    if (node.changes.length) {
      side.append(make('h3', null, 'What changed it'));
      for (const change of node.changes) {
        side.append(make('p', 'cambrian-tools-change', `commit ${change.number}: ${change.what}`));
      }
    }
    return side;
  }

  console() {
    const lines = this.page.ask(ASK.console) ?? [];
    const list = make('div', 'cambrian-tools-list cambrian-tools-wide');
    list.setAttribute('role', 'log');
    if (!lines.length) list.append(make('p', 'cambrian-tools-empty', 'Nothing has been said yet.'));
    for (const line of lines) {
      const row = make('div', `cambrian-tools-row cambrian-tools-${line.kind}`);
      if (line.problem) row.classList.add('cambrian-tools-problem');
      row.append(make('span', 'cambrian-tools-faint', clock(line.at)), make('span', 'cambrian-tools-text', line.text));
      if (line.times > 1) row.append(make('span', 'cambrian-tools-mark', `×${line.times}`));
      list.append(row);
    }
    this.body.append(list);
  }

  network() {
    const requests = this.page.ask(ASK.network) ?? [];
    // Until one is chosen, the page's own request is the one shown.
    if (this.asked == null && requests.length) this.asked = requests[0].id;
    const list = make('div', 'cambrian-tools-list');
    if (!requests.length) list.append(make('p', 'cambrian-tools-empty', 'No requests have been made yet.'));
    for (const request of requests) {
      const row = make('button', 'cambrian-tools-row cambrian-tools-request');
      if (request.error) row.classList.add('cambrian-tools-problem');
      if (request.id === this.asked) row.setAttribute('aria-selected', 'true');
      const outcome = request.status ?? request.progress;
      const took = request.took == null ? '…' : `${Math.round(request.took * 1000)} ms`;
      row.append(
        make('span', 'cambrian-tools-faint', clock(request.started)),
        make('span', 'cambrian-tools-kind', request.method),
        make('span', 'cambrian-tools-text', request.name),
        make('span', 'cambrian-tools-mark', String(outcome)),
        request.progress === 'receiving' ? make('span', 'cambrian-tools-mark cambrian-tools-arriving', 'still arriving') : '',
        make('span', 'cambrian-tools-faint', request.type ?? ''),
        make('span', 'cambrian-tools-faint', size(request.received)),
        make('span', 'cambrian-tools-faint', took),
        make('span', 'cambrian-tools-faint', `for ${request.who === 'navigation' ? 'the page' : `the ${request.who}`}`),
      );
      row.addEventListener('click', () => {
        this.asked = request.id;
        this.draw();
      });
      list.append(row);
    }
    this.body.append(list, this.exchange());
  }

  /// One request in full, beside the list.
  exchange() {
    const side = make('div', 'cambrian-tools-side');
    const request = this.asked == null ? null : this.page.ask(ASK.request, this.asked);
    side.dataset.about = `request ${this.asked}`;
    if (request?.progress === 'receiving') side.dataset.arriving = 'yes';
    if (!request) {
      side.append(make('p', 'cambrian-tools-empty', 'Choose a request to see what was sent and what came back.'));
      return side;
    }
    side.append(make('h3', null, `${request.method} ${request.url}`));
    const facts = make('dl');
    const fact = (name, value) => {
      if (value == null || value === '') return;
      facts.append(make('dt', null, name), make('dd', null, String(value)));
    };
    const headers = (list) => (list ?? []).map(([name, value]) => `${name}: ${value}`).join('\n');
    fact('asked by', request.who === 'navigation' ? 'the page' : `the ${request.who}`);
    const arriving = request.progress === 'receiving';
    fact('outcome', request.why ? `${request.progress}: ${request.why}` : (request.status ?? request.progress));
    if (arriving) fact('state', 'still arriving: the server keeps this answer open and adds to it. What it adds shows at the end of the body below, and one line at a time in the Console.');
    fact('first answer', request.after == null ? null : `${Math.round(request.after * 1000)} ms`);
    fact('took', request.took == null ? null : `${Math.round(request.took * 1000)} ms`);
    fact('received', size(request.received));
    fact('sent headers', headers(request.asked));
    fact('sent body', request.sent);
    fact('answer headers', headers(request.answered));
    fact(arriving ? 'answer body so far' : 'answer body', request.received ? request.body : null);
    side.append(facts);
    const copy = make('button', 'cambrian-tools-tab', 'Copy as curl');
    copy.addEventListener('click', () => navigator.clipboard?.writeText(request.curl));
    side.append(copy);
    return side;
  }

  history() {
    const moments = this.page.ask(ASK.history) ?? [];
    const list = make('div', 'cambrian-tools-list cambrian-tools-wide');
    if (!moments.length) list.append(make('p', 'cambrian-tools-empty', 'The page has not been built yet.'));
    const latest = moments.at(-1)?.number;
    for (const moment of moments) {
      const row = make('button', 'cambrian-tools-row');
      const showing = this.shown ?? latest;
      if (moment.number === showing) row.setAttribute('aria-selected', 'true');
      row.append(
        make('span', 'cambrian-tools-faint', clock(moment.at)),
        make('span', 'cambrian-tools-kind', `commit ${moment.number}`),
        make('span', 'cambrian-tools-text', moment.summary),
        make('span', 'cambrian-tools-faint', `after ${moment.cause}`),
      );
      row.addEventListener('click', () => {
        // The latest is the page as it is, which goes on changing.
        this.shown = moment.number === latest ? null : moment.number;
        this.page.showAt(this.shown);
        this.draw();
      });
      list.append(row);
    }
    this.body.append(list);
  }

  /// Draws an outline over a node in the page, or takes it away.
  point(id) {
    const element = id == null || this.panel.hidden ? null : this.page.element(id);
    this.outline.hidden = !element;
    if (!element) return;
    const box = element.getBoundingClientRect();
    Object.assign(this.outline.style, {
      left: `${box.left}px`,
      top: `${box.top}px`,
      width: `${box.width}px`,
      height: `${box.height}px`,
    });
  }
}
