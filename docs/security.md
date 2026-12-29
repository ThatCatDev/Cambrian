# Security

The short version: code from the internet runs only in sandboxed processes, those processes are given almost nothing, and the shell checks everything they send.

## Trust boundaries

```mermaid
flowchart TB
    subgraph trusted [Trusted: full access to the user's machine]
        shell[Shell]
    end

    subgraph semi [Chromium's own trust model]
        engine[browser-chromium:<br/>network, profile, GPU]
    end

    subgraph untrusted [Untrusted: runs code from the internet]
        renderer[Chromium renderers]
        app[browser-app, one per origin]
    end

    shell <-->|"strictly decoded messages"| engine
    shell <-->|"strictly decoded messages,<br/>tree changes validated"| app
    engine <-->|Chromium IPC| renderer
```

| Process | Reads from the internet | Can touch |
| --- | --- | --- |
| Shell | Response headers and bodies it fetches for apps (passed on, not interpreted, except the media type) | Everything |
| `browser-chromium` | Network responses | Network, the Chromium profile, the GPU. Not sandboxed, as in any Chromium-based browser |
| Chromium renderer | HTML, CSS, JS | Almost nothing: Chromium's sandbox |
| `browser-app` | Wasm components, documents | Only the socket to the shell |

## The app process sandbox

`browser-app` confines itself as it starts, before it reads a byte from any site.

```mermaid
sequenceDiagram
    participant S as Shell
    participant P as browser-app

    S->>P: start, with one socket
    Note over P: close every other inherited file descriptor
    Note over P: apply a deny-by-default sandbox profile to itself
    Note over P: from here: no files, no connections, no new programs
    S->>P: Start (bytes from the internet)
    Note over P: only now is untrusted input read
```

After that it can compute and talk to the shell. Everything else it needs, it asks for:

| Need | How |
| --- | --- |
| A network request | Asks the shell, which checks the origin |
| To store a value | Asks the shell, which checks the size limit |
| To keep compiled code | Hands it to the shell, which files it under the origin |

This is macOS only so far. On other systems the process says so on standard error and runs unconfined.

## Layers around an app

An attacker's code has to get through each of these in turn.

```mermaid
flowchart TB
    code[App code] --> l1["1. WebAssembly: memory-safe, no ambient access.<br/>Only the imports in ui.wit exist."]
    l1 --> l2["2. Host limits: 256 MiB of memory<br/>and a time limit per call."]
    l2 --> l3["3. The OS sandbox on browser-app:<br/>no files, network or processes."]
    l3 --> l4["4. The shell decodes every message strictly, checks every<br/>tree change, and makes the origin checks itself."]
    l4 --> user[The user's machine and other sites]
```

Layers 1 and 2 are what an honest app meets. Layers 3 and 4 are for the case where an app has broken out of WebAssembly, by a bug in the compiler or runtime: it then owns a process that still cannot open a file or a connection, talking to a shell that still does not believe it.

## Origins

The unit of isolation is the origin: scheme, host and port.

- **One app process per origin.** Apps of different origins never share a process. Apps of the same origin do, so they are separated from each other only by WebAssembly.
- **Requests go only to the app's own origin**, and the origin is the one the shell recorded when it loaded the app. The app process is never asked.
- **No cookies.** App requests carry none of the user's cookies and `Set-Cookie` is dropped, so an app cannot act as the signed-in user of its own site, and cannot be used to ride a session.
- **Redirects are handed back**, not followed, so a request cannot be steered to another origin.
- **A document's app and islands must be on the document's origin.**
- **Kept compiled code is filed by origin** and only handed to that origin's process. Machine code cannot be verified, so this is what stops one site from planting code for another.

## Things an app cannot do, by construction

Because the interface is write-only and the browser does the work:

- It cannot read the pixels of its page, or anything else on screen.
- It cannot see where the pointer is outside its own surfaces.
- It cannot intercept a link, change where one goes after the click, or see that one was followed.
- It cannot tell that the developer tools are open.
- It cannot learn the time of day, the user's files, environment, or language settings.
- It cannot measure layout, so it cannot fingerprint fonts by measuring text.

## Known gaps

These are stated in the README's limits and repeated here because they matter for trust:

- `browser-chromium` itself is not sandboxed.
- App process sandboxing exists on macOS only.
- A process that an app broke out of could leave bad compiled code for its *own* origin's later processes.
- A recording in a prerendered document tells the server the random numbers the app starts with. An app should derive secrets after start-up, not during it.
- Permission prompts for web pages are not remembered between requests.
