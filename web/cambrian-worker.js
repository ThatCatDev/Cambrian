// Runs one app, in a worker of its own.
//
// An app is a WebAssembly component, the very file the Cambrian browser
// loads. Here a web browser's own engine runs it:
//
// 1. cambrian-apps.wasm takes the component apart into the modules a web
//    browser can load and a script that joins them. That is the standard
//    tool for it (js-component-bindgen), run here on arrival. What comes
//    of it is kept by the app's hash, so it is done once per app.
// 2. The app is given what it is given in Cambrian and nothing more: the
//    page's interface, its store, requests, random numbers, how long it
//    has been running, and somewhere to print. Anything else it asks for
//    stops it, with the words Cambrian stops it with.
// 3. What it commits, prints and asks for is posted to the page, where
//    Cambrian's core answers by the browser's own rules (cambrian.js).
//
// A worker, so that an app that never returns can be stopped, and so that
// nothing of the page is in its reach.

/// What an app is given. `host` is where its calls go:
/// commit(changes), wrote(stream, bytes), logged(level, text),
/// fetch(id, request), get(key), set(key, value), remove(key), and the
/// limits maxRandom and clockStep.
export function given(host) {
  const began = performance.now();
  let pending = [];
  const change = (name) => (fields) => pending.push({ [name]: fields });
  const to = {
    create: change('CreateNode'), text: change('SetText'), style: change('SetStyle'),
    state: change('SetStateStyle'), semantics: change('SetSemantics'), link: change('SetLink'),
    drawing: change('SetDrawing'), append: change('AppendChild'), insert: change('InsertBefore'),
    remove: change('Remove'), listen: change('Listen'), unlisten: change('Unlisten'),
  };

  class OutputStream {
    constructor(stream) { this.stream = stream; }
    checkWrite() { return 4096n; }
    write(bytes) { host.wrote(this.stream, bytes); }
    blockingWriteAndFlush(bytes) { host.wrote(this.stream, bytes); }
    flush() {}
    blockingFlush() {}
    subscribe() { return new Pollable(); }
  }
  class InputStream {
    // There is never anything to read.
    read() { throw { tag: 'closed' }; }
    blockingRead() { throw { tag: 'closed' }; }
    subscribe() { return new Pollable(); }
  }
  class Pollable {
    ready() { return true; }
    block() {}
  }
  class IoError {
    toDebugString() { return ''; }
  }

  const random = (length) => {
    if (length > host.maxRandom) throw new Error('too many random bytes asked for at once');
    return crypto.getRandomValues(new Uint8Array(Number(length)));
  };
  const word = () => new DataView(random(8).buffer).getBigUint64(0, true);
  const step = BigInt(host.clockStep);

  const interfaces = {
    'browser:ui/tree': {
      createNode: (id, kind) => to.create({ id, kind }),
      setText: (id, text) => to.text({ id, text }),
      setStyle: (id, style) => to.style({ id, style }),
      setStateStyle: (id, state, style) => to.state({ id, state, style }),
      setSemantics: (id, semantics) => to.semantics({ id, semantics }),
      setLink: (id, url) => to.link({ id, url }),
      setDrawing: (id, commands) => to.drawing({ id, commands }),
      appendChild: (parent, child) => to.append({ parent, child }),
      insertBefore: (parent, child, before) => to.insert({ parent, child, before }),
      remove: (id) => to.remove({ id }),
      listen: (id, kind) => to.listen({ id, kind }),
      unlisten: (id, kind) => to.unlisten({ id, kind }),
      commit: () => {
        host.commit(pending);
        pending = [];
      },
    },
    'browser:ui/http': { fetch: (id, request) => host.fetch(id, request) },
    'browser:ui/storage': {
      get: (key) => host.get(key),
      set: (key, value) => {
        const refused = host.set(key, value);
        // What is thrown that is not an Error is the call's own failure.
        if (refused) throw refused;
      },
      remove: (key) => host.remove(key),
    },
    'browser:ui/console': {
      log: (level, message) => host.logged(['debug', 'info', 'warn', 'error'].indexOf(level), message),
    },
    'wasi:random/random': { getRandomBytes: random, getRandomU64: word },
    'wasi:random/insecure-seed': { insecureSeed: () => [word(), word()] },
    'wasi:clocks/monotonic-clock': {
      // No finer than Cambrian tells it.
      now: () => (BigInt(Math.floor((performance.now() - began) * 1e6)) / step) * step,
      resolution: () => step,
    },
    // What a language's own start-up touches, in a form that does nothing:
    // no input, no environment, no directories.
    'wasi:cli/stdout': { getStdout: () => new OutputStream(0) },
    'wasi:cli/stderr': { getStderr: () => new OutputStream(1) },
    'wasi:cli/stdin': { getStdin: () => new InputStream() },
    'wasi:cli/environment': { getEnvironment: () => [], getArguments: () => [], initialCwd: () => undefined },
    'wasi:filesystem/preopens': { getDirectories: () => [] },
    'wasi:io/streams': { OutputStream, InputStream },
    'wasi:io/error': { Error: IoError },
    'wasi:io/poll': { Pollable, poll: () => new Uint32Array(0) },
  };

  // Everything else an app asks for is there to be asked for, and stops
  // it if it is: files, sockets, the time of day, exiting.
  const rest = (name, known) => new Proxy(known, {
    get(known, wanted) {
      if (wanted in known || typeof wanted !== 'string') return known[wanted];
      if (/^[A-Z]/.test(wanted)) return class {};
      return () => {
        const spelled = wanted.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
        throw new Error(`it used \`${name}#${spelled}\`, which apps are not given`);
      };
    },
  });
  return new Proxy({}, {
    get(_, name) {
      if (typeof name !== 'string') return undefined;
      const unversioned = name.replace(/@.*$/, '');
      return rest(unversioned, interfaces[unversioned] ?? {});
    },
    has: () => true,
  });
}

/// Starts an app from the files it was taken apart into (the first is its
/// script). Gives what the app exports: init, onEvent and onResponse.
export async function begin(files, host, load = loaded) {
  const [[, script], ...modules] = files;
  const byName = new Map(modules);
  const { instantiate } = await load(script);
  return instantiate((name) => WebAssembly.compile(byName.get(name)), given(host));
}

async function loaded(script) {
  const address = URL.createObjectURL(new Blob([script], { type: 'text/javascript' }));
  try {
    return await import(address);
  } finally {
    URL.revokeObjectURL(address);
  }
}

/// Takes an app apart with cambrian-apps.wasm: its files, each a name and
/// its bytes, or an error saying why it cannot be.
export function unwrapped(tool, app) {
  const at = tool.unwrap_alloc(app.length);
  new Uint8Array(tool.memory.buffer, at, app.length).set(app);
  const count = tool.unwrap_app(at, app.length);
  const answer = new Uint8Array(tool.memory.buffer, tool.unwrap_answer(), tool.unwrap_answer_length()).slice();
  if (count < 0) throw new Error(`it is not an app this can run: ${new TextDecoder().decode(answer)}`);
  return answer;
}

/// The files in what `unwrapped` gave.
export function files(answer) {
  const view = new DataView(answer.buffer, answer.byteOffset, answer.byteLength);
  const found = [];
  for (let at = 0; at < answer.length;) {
    const name = view.getUint32(at, true);
    const file = view.getUint32(at + 4 + name, true);
    const from = at + 8 + name;
    found.push([new TextDecoder().decode(answer.subarray(at + 4, at + 4 + name)), answer.subarray(from, from + file)]);
    at = from + file;
  }
  return found;
}

// What follows is the worker itself.

const inWorker = typeof WorkerGlobalScope !== 'undefined' && self instanceof WorkerGlobalScope;
if (inWorker) {
  let app = null; // What the app exports, once it has started.
  let calls = Promise.resolve(); // One call at a time, in the order they came.
  addEventListener('message', ({ data }) => {
    calls = calls.then(() => heard(data)).catch(stopped);
  });

  let store = null; // The core the app's store is kept in.
  async function heard({ start, event, response, full }) {
    // Not a call into the app, so nothing returns from it.
    if (full) return void store?.cambrian_store_full(full[0] ? 1 : 0);
    if (start) app = await started(start);
    else if (!app) return;
    else if (event) app.onEvent(...event);
    else if (response) app.onResponse(...response);
    postMessage({ returned: true });
  }

  function stopped(error) {
    app = null;
    const why = error?.message ?? String(error);
    postMessage({ stopped: `The app stopped: ${why}` });
    close();
  }

  async function started({ core, tool, taken, shelf, place, met, bytes, url, kept, full }) {
    const began = performance.now();
    const unwrappedApp = await kept_or_unwrapped({ tool, taken, shelf, place, met, bytes });
    // The store is Cambrian's own, in an instance of the core here, since
    // the app reads it and expects the answer at once.
    store = (await WebAssembly.instantiate(core, {})).exports;
    store.cambrian_store_full(full ? 1 : 0);
    const written = (bytes) => {
      const at = store.cambrian_alloc(bytes.length);
      new Uint8Array(store.memory.buffer, at, bytes.length).set(bytes);
      return [at, bytes.length];
    };
    const answer = () => new Uint8Array(store.memory.buffer, store.cambrian_answer(), store.cambrian_answer_length()).slice();
    const keep = () => {
      store.cambrian_store_kept();
      postMessage({ kept: answer() });
    };
    const utf8 = new TextEncoder();
    store.cambrian_store_begin(...written(kept ?? new Uint8Array(0)));

    const host = {
      maxRandom: store.cambrian_limit(1),
      clockStep: store.cambrian_limit(2),
      commit: (changes) => postMessage({ commit: JSON.stringify(changes) }),
      wrote: (stream, bytes) => postMessage({ wrote: [stream, bytes] }),
      logged: (level, text) => postMessage({ logged: [level, text] }),
      fetch: (id, request) => postMessage({ fetch: [id, request] }),
      get: (key) => (store.cambrian_store_get(...written(utf8.encode(key))) ? answer() : undefined),
      set: (key, value) => {
        if (!store.cambrian_store_set(...written(utf8.encode(key)), ...written(value))) {
          return new TextDecoder().decode(answer());
        }
        keep();
      },
      remove: (key) => {
        store.cambrian_store_remove(...written(utf8.encode(key)));
        keep();
      },
    };
    const exports = await begin(files(unwrappedApp.answer), host);
    // From here the app's own time is counted.
    postMessage({ ready: { took: performance.now() - began, fresh: unwrappedApp.fresh } });
    exports.init(url);
    return exports;
  }

  /// What the app was taken apart into: what the page found kept of it
  /// from last time, or what the tool the page compiled makes of it now.
  /// That step is the slow one, and the same app comes out the same, so
  /// it is kept, with a note that an app from this address has been met.
  async function kept_or_unwrapped({ tool, taken, shelf, place, met, bytes }) {
    const kept = place ? await caches.open(shelf).catch(() => null) : null;
    const note = () => kept?.put(met, new Response('')).catch(() => {});
    if (taken) {
      await note();
      return { answer: taken, fresh: false };
    }
    const { exports } = await WebAssembly.instantiate(tool, {});
    const answer = unwrapped(exports, bytes);
    await kept?.put(place, new Response(answer)).catch(() => {});
    await note();
    return { answer, fresh: true };
  }
}
