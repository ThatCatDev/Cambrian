// The page's side of running an app: starts the worker the app runs in
// (cambrian-worker.js) and answers what it posts. Fetched only by a page
// that meets an app.
//
// Every answer is Cambrian's own. What the app commits goes through the
// core's tree; what it prints, how many requests it may have waiting and
// how long a call may take are the core's rules (crates/platform-core).
// This file carries messages between the two and does what only a page
// can: make the requests, keep the store, and stop the worker.

const here = new URL('.', import.meta.url);

/// Runs the app in `bytes`, which came from `url`, as `page`'s app.
export async function run(page, bytes, url) {
  const running = new Running(page, url);
  await running.start(bytes);
  return running;
}

class Running {
  constructor(page, url) {
    this.page = page;
    this.url = url;
    this.waiting = 0; // Calls made into the app that have not returned.
    this.worker = new Worker(new URL('cambrian-worker.js', here), { type: 'module' });
    this.worker.addEventListener('message', ({ data }) => this.posted(data));
    this.worker.addEventListener('error', (event) => this.stop(`The app stopped: ${event.message ?? 'it could not be started'}`));
  }

  async start(bytes) {
    const { page } = this;
    page.core('cambrian_app_begin');
    this.maxCall = page.wasm.cambrian_limit(0);
    const kept = await stored().catch(() => null);
    this.worker.postMessage({
      start: { core: page.module, tool: new URL('cambrian-apps.wasm', here).href, bytes, url: this.url.href, kept },
    });
  }

  posted({ ready, commit, wrote, logged, fetch, kept, returned, stopped }) {
    const { page } = this;
    if (this.over) return;
    if (ready) {
      const how = ready.fresh ? 'taken apart for this browser' : 'as it was kept from last time';
      page.core('cambrian_noted', `The app was ${how} in ${Math.round(ready.took)} ms and is starting.`);
      this.called();
    } else if (commit) {
      const answer = page.core('cambrian_app_commit', commit);
      if (answer.stopped) return this.stop(answer.stopped, true);
      page.draw(answer);
    } else if (wrote) page.core('cambrian_app_wrote', wrote[1], wrote[0]);
    else if (logged) page.core('cambrian_app_logged', logged[1], logged[0]);
    else if (fetch) this.fetch(...fetch);
    else if (kept) keep(kept).catch(() => {});
    else if (returned) {
      this.waiting -= 1;
      clearTimeout(this.timer);
      if (this.waiting > 0) this.watch();
      page.wasm.cambrian_app_returned(page.now());
    } else if (stopped) return this.stop(stopped);
    page.changed();
  }

  /// A call has been made into the app. One that does not return in the
  /// time Cambrian allows stops the app.
  called() {
    this.waiting += 1;
    if (this.waiting === 1) this.watch();
  }

  watch() {
    this.timer = setTimeout(() => this.stop('The app stopped responding.'), this.maxCall);
  }

  /// Something happened to a node. The app is told if the node listens
  /// for it, which the core's tree knows. True if it was.
  heard(id, event) {
    if (this.over) return false;
    if (!this.page.core('cambrian_app_heard', JSON.stringify(event), id)) return false;
    this.worker.postMessage({ event: [id, event] });
    this.called();
    return true;
  }

  /// Makes a request for the app, which may only ask where it came from.
  async fetch(id, request) {
    const { page } = this;
    const refused = page.core('cambrian_app_asked');
    if (refused) return this.stop(refused, true);
    let result;
    try {
      const to = new URL(request.url, this.url);
      const elsewhere = to.origin !== this.url.origin;
      const refusal = elsewhere ? `apps can only make requests to where they were loaded from (${this.url.origin})` : undefined;
      const response = await page.request(to, {
        method: request.method.toUpperCase(),
        headers: request.headers,
        body: request.body ?? undefined,
      }, 1, page.wasm, page.now, refusal);
      const body = new Uint8Array(await response.arrayBuffer());
      result = { tag: 'ok', val: { status: response.status, headers: [...response.headers], body } };
    } catch (error) {
      result = { tag: 'err', val: error.message ?? String(error) };
    }
    if (this.over) return;
    page.wasm.cambrian_app_answered();
    this.worker.postMessage({ response: [id, result] });
    this.called();
  }

  stop(why, noted = false) {
    if (this.over) return;
    this.over = true;
    clearTimeout(this.timer);
    this.worker.terminate();
    if (!noted) this.page.core('cambrian_app_stopped', why);
    this.page.notice(why);
    this.page.changed();
  }
}

// What an app stores is kept in the web browser's own database for this
// origin, as the bytes Cambrian's store writes.

function database() {
  return new Promise((found, failed) => {
    const opening = indexedDB.open('cambrian', 1);
    opening.onupgradeneeded = () => opening.result.createObjectStore('kept');
    opening.onsuccess = () => found(opening.result);
    opening.onerror = () => failed(opening.error);
  });
}

async function stored() {
  const kept = (await database()).transaction('kept').objectStore('kept').get('store');
  return new Promise((found, failed) => {
    kept.onsuccess = () => found(kept.result ?? null);
    kept.onerror = () => failed(kept.error);
  });
}

async function keep(bytes) {
  (await database()).transaction('kept', 'readwrite').objectStore('kept').put(bytes, 'store');
}
