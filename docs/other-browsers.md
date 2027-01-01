# In other browsers

A document is made for Cambrian, but a link to one may be opened in any browser. So that it shows something there, a server can answer a browser that is not Cambrian with a web page that shows the document: Cambrian's own document reader, built as WebAssembly, and a script that makes HTML of what it reads.

The example server does this, so `https://examples.cambrian.floretos.com/index.page` opens in Chrome, Firefox or Safari too.

## What is sent to whom

The address is the same for everyone. The server looks at who is asking:

| Who asks | What tells the server | What it sends |
| --- | --- | --- |
| Cambrian, for an address typed or a link in a document | Its request is not a browser going to a page (no `Sec-Fetch-Dest: document`) | The document or app itself |
| Cambrian's web engine, following a link in a web page | `Cambrian/0.1` in its `User-Agent` | The document or app itself, which Cambrian then takes over |
| Another browser going to the address | `Sec-Fetch-Dest: document` and no `Cambrian` in its `User-Agent` | A small web page |
| That web page's script | Not a browser going to a page | The document itself |

The web page is the same for every address. Its script asks for the address it was opened at, gets the real document, and shows it.

## How the page is shown

1. `cambrian.wasm` reads the document. It is not a second reader: `web/src/lib.rs` compiles the very files that read a document in the browser (`crates/platform-host/src/document` and `tree.rs`), with the types of `wit/ui.wit`. So markup, a stream of changes and a live page's changes mean the same thing in both places, and a document at fault gives the same error.
2. The reader answers each piece of the document with the changes that build the page, the ones Cambrian's own renderer is given, as JSON.
3. `cambrian.js` makes HTML of them. A node is an element, a node's style is a CSS rule of its own, styles for hovered, pressed and focused are `:hover`, `:active` and `:focus` rules, an animation is a `@keyframes` rule, and a surface is a canvas its commands are drawn on.

The page is shown as it arrives, as in Cambrian. A live page stays connected and is changed as its server sends changes. A press or typing on a node the server listens to is posted to the document's `events` address in the same words Cambrian posts, so the server cannot tell the two apart. If the connection goes, the page is asked for again.

## Using it on your own server

```sh
web/build.sh some/folder      # writes cambrian.wasm, cambrian.js and cambrian.css there
```

Serve that folder, and answer other browsers' visits to your documents with a page like the one in `examples/live-go/main.go` (`forOtherBrowsers`): a stylesheet link, an empty element, and

```html
<script type="module">
import { show } from "/_cambrian/cambrian.js";
show(location.href, document.getElementById("page"));
</script>
```

Send `Vary: Sec-Fetch-Dest, User-Agent` with both answers, so that nothing in between hands one browser the other's.

## What is not the same

- **Apps do not run.** An address that is an app shows a notice, and a document that hands its page or part of it to an app is shown as the document wrote it, with a notice. Running them needs the apps turned into something a web browser can load, which is not built.
- **Layout is the web browser's.** Cambrian lays a page out with its own engine and a web browser with its flexbox. The two agree on the examples, but text is measured by each browser's own fonts, so lines can break in other places.
- **The tools are the web browser's.** Find, zoom, selection, the tab key and the developer tools are whatever that browser does with HTML, not Cambrian's.
- **Nothing is sandboxed as Cambrian sandboxes it.** The reader runs as WebAssembly in the page, and the page is an ordinary web page of that origin.
- A surface is drawn but hears nothing: the pointer is not sent to anyone, since only an app listens to a surface.
- Text in a surface is drawn in the system's font at the size given, and may not be as wide as in Cambrian.
- The page area is the whole window; there is no bar, so a document's colour does not tint anything.
