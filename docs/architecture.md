# Architecture

## Processes

The browser is several programs. The shell starts the others and is the only one the user's files, network and screen are open to in full.

```mermaid
flowchart TB
    shell["browser (shell)<br/>window, tabs, address bar<br/>network requests for apps<br/>each origin's store"]

    subgraph chromium [Chromium]
        engine["browser-chromium<br/>one for all tabs<br/>network, profile, painting"]
        renderer["Helper (Renderer)<br/>scripts and layout<br/>one per site<br/>SANDBOXED"]
        other["Helper (GPU, network, storage)"]
        engine --> renderer
        engine --> other
    end

    subgraph apps [App platform]
        appA["browser-app<br/>origin A<br/>SANDBOXED"]
        appB["browser-app<br/>origin B<br/>SANDBOXED"]
    end

    shell -->|Unix socket, one connection per tab| engine
    shell -->|Unix socket| appA
    shell -->|Unix socket| appB
```

| Process | How many | Runs | Confined |
| --- | --- | --- | --- |
| `browser` | 1 | The shell: UI, tabs, history, the requests and storage apps ask for | No |
| `browser-chromium` | 1 for all tabs | Chromium's browser side: network, cookies, cache, painting | No (as in any Chromium browser) |
| Chromium helpers | Several | Page scripts and layout (renderer), GPU, network service | Renderers yes, by Chromium's sandbox |
| `browser-app` | 1 per origin that has an app or document open | Wasmtime, running that origin's apps and reading its documents | Yes: no files, no network, no new processes |

Code from the internet only ever runs in the two sandboxed kinds: Chromium's renderers and `browser-app`.

## Crates

```mermaid
flowchart TB
    subgraph main [Main workspace]
        shell[crates/shell]
        render[crates/platform-render]
        host[crates/platform-host]
        sandbox[crates/sandbox]
        ipc[crates/engine-ipc]
        surf[crates/surface-share]
        sdk[crates/guest-sdk-rust]
    end

    subgraph other [Separate workspace]
        cef[engines/chromium]
    end

    wit[wit/ui.wit]

    shell --> render
    shell --> host
    shell --> ipc
    shell --> surf
    render --> host
    host --> sandbox
    host --> wit
    sdk --> wit
    cef --> ipc
    cef --> surf
```

| Path | What it is |
| --- | --- |
| `crates/shell` | The GPUI app. Builds `browser`, `browser-app` (the app process) and `browser-doc` (a tool for documents). |
| `crates/engine-ipc` | The messages between the shell and the web engine. Both sides depend on it. |
| `crates/surface-share` | Passes GPU surfaces between processes on macOS. |
| `engines/chromium` | The web engine. Its own Cargo workspace, because it builds against Chromium and has nothing else in common. |
| `wit/ui.wit` | The contract of the app platform: every call an app can make. |
| `crates/platform-host` | Runs apps (Wasmtime), reads documents, holds each page's tree. The body of `browser-app`. |
| `crates/platform-render` | Draws a tree with GPUI in the shell, and sends events back. Also the developer tools. |
| `crates/guest-sdk-rust` | `browser-ui`: the library apps written in Rust use. Compiled into the app, not the browser. |
| `crates/sandbox` | Applies the operating system's sandbox to a process (macOS so far). |

`platform-host` is used twice, on purpose. Inside `browser-app` it runs the app and produces changes. Inside the shell its tree type holds the page and checks every change that arrives. The shell never trusts that the app process sent something valid.

## Inside the shell

```mermaid
flowchart TB
    subgraph Browser [Browser: one per window]
        tabs[Tabs]
        addr[Address bar]
        dev[Developer tools]
    end

    subgraph Tab [Tab]
        hist[History]
        eng[Engine view connection]
        appview[AppView, when showing an app or document]
        net[Network log]
    end

    tabs --> Tab
    eng -->|ToEngine / FromEngine| chromium[(browser-chromium)]
    appview -->|ToApp / FromApp| appproc[(browser-app)]
    Tab --> fetch[fetch.rs: what does this URL serve?]
    Tab --> broker[broker.rs: requests and storage for apps]
```

Every tab has a connection to the web engine, even while it shows an app. A tab shows one thing at a time: either the engine's page, or an `AppView` laid over it. Going between the two is described in [Two engines, one address bar](two-engines.md).

Main files in `crates/shell/src`:

| File | Job |
| --- | --- |
| `main.rs` | The window: bar, tabs, menus, key bindings, the page area. |
| `tab.rs` | One tab: its engine connection, what it shows, its state. |
| `history.rs` | Back and forward across both engines. |
| `engine.rs` | Starting `browser-chromium` and connecting views to it. |
| `fetch.rs` | Asking a server what a URL is, and downloading apps and documents. |
| `app_process.rs` | Starting `browser-app` processes, one per origin, and talking to them. |
| `broker.rs` | The origin checks: requests an app may make, and each origin's store. |
