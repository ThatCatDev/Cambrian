# In other browsers

A page made for Cambrian can be opened in Chrome, Firefox or Safari too. A server answers a browser that is not Cambrian with a small web page, and that page shows the document or runs the app: Cambrian's own core, built as WebAssembly, with a script that makes HTML of what it says.

The example server does this, so `https://examples.cambrian.floretos.com/index.page` opens in any browser, and so do the apps it links to.

![One core, two browsers](images/other-browsers.svg)

## Nothing is written twice

The page in another browser is not a second implementation of Cambrian. `crates/platform-core` is the crate the browser itself stands on, and `web/` compiles that same crate to WebAssembly (`cambrian.wasm`). What is in it:

| In `platform-core` | Used by Cambrian for | Used in another browser for |
| --- | --- | --- |
| The document reader | Reading `.page` and `.pagec` | The same |
| The tree and its checks | Every change an app or document makes | The same: a change is drawn only if the tree took it |
| `app.rs`: how many changes may be queued, how many requests may wait, how output becomes lines, how long a call may take | Answering an app's calls under Wasmtime | Answering them under the web browser's engine |
| `storage.rs` | An app's store | The same, kept in the web browser's database |
| `island.rs`: what an app given part of a document's page may change, and how its node numbers become the page's | Islands, each app on a thread of its own | Islands, each app in a worker of its own |
| `tools/`: console lines, a page's history, the record of requests and the file it is saved as, the faults and how they are typed, how fast a slower network lets an answer through, what assistive technology is told and what is wrong with it, find in page | The developer tools' panes, and the find bar | The tools' panes (find is the web browser's own) |
| `address.rs`: what origin an address has, where a link leads, where an app may send a request | Before every request made for an app | The same: the script asks the core, and has no rule of its own |

What is written for the web only is what has to be: the script that makes HTML elements (`cambrian.js`), the panel that draws the tools (`cambrian-tools.js`), and the worker an app runs in.

An app is not built twice either. See [Apps](#apps).

## What is sent to whom

The address is the same for everyone. The server looks at who is asking:

| Who asks | What tells the server | What it sends |
| --- | --- | --- |
| Cambrian, for an address typed or a link in a document | Its request is not a browser going to a page (no `Sec-Fetch-Dest: document`) | The document or app itself |
| Cambrian's web engine, following a link in a web page | `Cambrian/0.1` in its `User-Agent` | The document or app itself, which Cambrian then takes over |
| Another browser going to the address | `Sec-Fetch-Dest: document` and no `Cambrian` in its `User-Agent` | A small web page |
| That web page's script | Not a browser going to a page | The document or app itself |

The web page is the same for every address. Its script asks for the address it was opened at, gets the real thing, and shows it.

## Documents and live pages

1. `cambrian.wasm` reads the document as it arrives and applies each batch of changes to its tree, which checks them as Cambrian's does.
2. It hands the script the changes the tree took, the ones Cambrian's own renderer is given, as JSON.
3. `cambrian.js` makes HTML of them. A node is an element, a node's style is a CSS rule of its own, styles for hovered, pressed and focused are `:hover`, `:active` and `:focus` rules, an animation is a `@keyframes` rule, and a surface is a canvas its commands are drawn on.

A live page stays connected and is changed as its server sends changes. A press or typing on a node the server listens to is posted to the document's `events` address in the same words Cambrian posts, so the server cannot tell the two apart. If the connection goes, the page is asked for again.

## Apps

An app's address runs the app, and a document that hands its page to an app is shown first and then taken over by it, as in Cambrian. The file is the one Cambrian loads. Nobody converts it at build time and no second file is served.

1. **Taken apart on arrival.** An app is a WebAssembly component. A web browser's engine loads the modules a component is made of, but not a component. `cambrian-apps.wasm` is the standard tool for that step (`js-component-bindgen`, which `jco` is built on), itself compiled to WebAssembly so it runs in the page. It is 4 MB (about 0.8 MB compressed) and is fetched only by a page that meets an app it has not taken apart before. It is fetched beside the app and compiled as it arrives, not after the app has come: the page starts on it as soon as it knows an app is on its way from an address it has not had one from.
2. **Kept by hash.** What comes of that step is kept in the web browser's cache under the app's SHA-256, so it is done once per app. The counter example took 285 ms the first time and 31 ms after. This is the same idea as Cambrian keeping compiled code ([Starting fast](starting-fast.md)).
3. **Run in a worker.** `cambrian-worker.js` runs the app in a worker of its own, and gives it what Cambrian gives it and nothing more: the page's interface, its store, requests, the console, random numbers, how long it has been running (to the millisecond, as in Cambrian), and somewhere to print. Anything else an app asks for (files, sockets, the time of day, exiting) stops it, with the message Cambrian stops it with.
4. **Answered by the core.** What the app commits, prints and asks for is posted to the page, where `cambrian.wasm` answers by the browser's rules. The tree checks every change, so an app that breaks a rule is stopped with the same words. Requests go only to where the app came from, as in Cambrian.
5. **Stopped if it does not return.** A call into the app that takes longer than Cambrian allows (five seconds) ends the worker, and the page says "The app stopped responding."

An app hands over values in the web's shape (`"text-input"`, `{ tag, val }`, `fontSize`), and Cambrian's types are the Rust ones (`TextInput`, `font_size`). `web/src/shaped.rs` reads one as the other by asking each type what its cases and fields are called, so no type is described a second time.

## The developer tools

Press alt-T, or add `?tools` to the address (`?tools=console` opens at a pane). `cambrian-tools.js` is fetched only then.

| Pane | What it shows |
| --- | --- |
| Tree | Every node, with an outline over the one pointed at. Choosing a node shows its style as a document writes it, its role, what it listens for, and which commits changed it. |
| Console | Each commit summed up, what an app printed or logged, each event it was told of, each change a live page's server sent and each event posted to it, and why an app was stopped. |
| Network | The page's own fetch, its app's download, what the app asked for and what a live page posted: status, type, size, time, headers, bodies, and the request as a `curl` command. The page's own request is shown until another is chosen. A live page's is marked *still arriving*, and its body grows as the server sends changes: scroll to its end and it is followed. |
| History | Every commit. Choosing one shows the page as it stood after it, while the page itself goes on underneath. |
| Faults | Rules that make requests fail, be answered with a status, or leave late (`api/ 503`, `* delay 2000`), typed as in Cambrian, and a store that takes nothing more. They apply to what the page's apps ask for and what a live page posts. |
| Accessibility | What assistive technology is told of, in the page's order, with where the tab key stops and what is wrong that can be checked without judgement: no name, no role, text too close in colour to what is behind it, pointer only. |

The Network pane also holds the page to a slower network (*Fast 4G*, *Slow 4G*, *3G*, the speeds Cambrian has) and saves the requests as a HAR file. The speed and the faults are kept for the tab, so a page can be loaded again under them; they are the tab's and end with it.

The panel asks the core and draws the answers. The lines, the summaries and the history are made by the code Cambrian's own tools use.

Cambrian's other panes are about things a web page cannot do or that the web browser's own tools do: stepping through an app and profiling it need Wasmtime (Chrome's own debugger can step through WebAssembly), and the Storage and Security panes are not here yet. Of the faults, *Compile afresh* and *The same every time* are about how Cambrian starts an app and are only there.

## Using it on your own server

```sh
web/build.sh some/folder
```

That writes `cambrian.wasm`, `cambrian.js`, `cambrian.css`, the tools (`cambrian-tools.js`, `cambrian-tools.css`) and what runs apps (`cambrian-app.js`, `cambrian-worker.js`, `cambrian-apps.wasm`). Serve the folder, with `application/wasm` for the `.wasm` files and compressed: the script writes each file with Brotli beside it (`cambrian.wasm.br`), a quarter of the size or less for WebAssembly, and `examples/live-go/compress.go` shows how a server chooses between the two, and answer other browsers' visits to your documents and apps with a page like the one in `examples/live-go/main.go` (`forOtherBrowsers`): a stylesheet link, an empty element, and

```html
<script type="module">
import { show } from "/_cambrian/cambrian.js";
show(location.href, document.getElementById("page"));
</script>
```

Send `Vary: Sec-Fetch-Dest, User-Agent` with both answers, so that nothing in between hands one browser the other's.

## What is not the same

- **A slower network is imitated after the fact.** Cambrian holds back what it reads from the server. A web page cannot, so the web browser downloads at full speed and the page hands the answer on no faster than the speed chosen. What is seen and timed is the same; what the server sees is not.
- **The sandbox is the web browser's.** In Cambrian an app runs in a process of its own that the system holds in, and Wasmtime counts its work and caps its memory. Here it runs in a worker: it is given only what it is handed and cannot reach the page, but there is no process of its own and no cap on memory beyond the web browser's. A call that runs too long is stopped by ending the worker, not by counting.
- **An app that takes a document over starts afresh.** Cambrian replays what the app was given when the document was made, so it builds the very page that was shown. Here the app simply starts, so what it builds may differ where it depends on the time or on chance.
- **Layout is the web browser's.** Cambrian lays a page out with its own engine and a web browser with its flexbox. The two agree on the examples, but text is measured by each browser's own fonts, so lines can break in other places.
- **The rest is the web browser's.** Find, zoom, selection and the tab key are whatever that browser does with HTML.
- Text in a surface is drawn in the system's font at the size given, and may not be as wide as in Cambrian.
- The page area is the whole window; there is no bar, so a document's colour does not tint anything.
- Keeping what an app was taken apart into needs a page served securely (`https`, or `localhost`). Elsewhere it is done on every visit.

Checked in Chrome. Firefox and Safari have not been tried.
