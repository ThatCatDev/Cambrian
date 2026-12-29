# The web engine

Web pages are rendered by Chromium, through the Chromium Embedded Framework (CEF). The code is in `engines/chromium`, a separate Cargo workspace that builds the `browser-chromium` program and its helper.

The shell knows nothing about Chromium. It knows the protocol in `crates/engine-ipc`: commands that go out (`ToEngine`) and reports that come back (`FromEngine`). Another engine that spoke the protocol could take its place, which is how Servo was used before Chromium.

## One process, many views

```mermaid
flowchart LR
    subgraph shell [Shell]
        t1[Tab 1]
        t2[Tab 2]
        t3[Tab 3]
        life[Lifeline]
    end

    subgraph engine [browser-chromium]
        v1[View 1]
        v2[View 2]
        v3[View 3]
        profile[(Profile:<br/>cookies, cache, site data)]
    end

    t1 <-->|connection| v1
    t2 <-->|connection| v2
    t3 <-->|connection| v3
    life -.->|first connection, carries nothing| engine
    v1 --- profile
    v2 --- profile
    v3 --- profile
```

- **One engine process for every tab.** Chromium allows one process per profile, and the profile is what makes a site you signed in to in one tab signed in in the next.
- **One connection per tab.** The shell creates a listening Unix socket and gives it to the engine as its standard input. Each tab connects and sends `OpenView` first.
- **The lifeline.** The first connection is never used for messages. When it closes, the shell has gone, and the engine exits. No engine is left behind if the shell crashes.
- **The profile** lives in `~/Library/Application Support/browser/chromium`. A second browser running at the same time cannot share it and gets a temporary one.

## What goes over a connection

```mermaid
sequenceDiagram
    participant S as Shell (tab)
    participant E as Engine (view)

    S->>E: OpenView
    E-->>S: Ready
    S->>E: Resize, SetVisible
    S->>E: Navigate url
    E-->>S: LoadStatus Started
    E-->>S: UrlChanged, HistoryChanged
    E-->>S: Request (each request the page makes)
    E-->>S: TitleChanged, Favicon
    E-->>S: Frame (again and again)
    E-->>S: LoadStatus Complete
    S->>E: MouseMove, MouseButton, Wheel, Key
    E-->>S: Frame
    S->>E: Traverse, Reload, SetZoom
    E-->>S: PermissionRequest
    S->>E: PermissionResponse
```

| Direction | Messages |
| --- | --- |
| Shell to engine | `Navigate`, `Resize`, `MouseMove`, `MouseLeft`, `MouseButton`, `Wheel`, `Key`, `Traverse`, `Reload`, `SetZoom`, `SetVisible`, `PermissionResponse`, `Shutdown` |
| Engine to shell | `Ready`, `Frame`, `UrlChanged`, `TitleChanged`, `LoadStatus`, `HistoryChanged`, `Favicon`, `Request`, `AppDocument`, `OpenTab`, `PermissionRequest`, `Crashed` |

Two of the reports exist only because of the app platform:

- `AppDocument { url }`: the page went to something only the app platform can show. See [Two engines, one address bar](two-engines.md).
- `Request { ... }`: a request the page made, for the Network pane. Chromium says that it was made, not what came back.

## How a frame reaches the screen

Chromium paints each view off screen ("off-screen rendering"). There is no Chromium window.

```mermaid
flowchart LR
    blink[Renderer: layout and paint] --> buf[Engine: a painted frame in memory]
    buf -->|copy| ios[IOSurface]
    ios -->|Mach port right| shell[Shell]
    shell --> layer[A native layer under the tab's page area]
    layer --> screen([Screen])
```

On macOS the engine copies each frame into an IOSurface and passes the shell a right to it over a Mach port, so the pixels are not sent through the socket. The shell only accepts surfaces from the engine process it started. Where there is no surface service (tests, other systems) the pixels go over the connection instead.

Chromium paints in software here, and each frame is copied once. Painting on the GPU straight into a shared surface is not built.

## Input

The shell owns the window, so it gets every key press and pointer move. When the tab shows a web page it translates them into `MouseMove`, `MouseButton`, `Wheel` and `Key` and sends them on. The engine feeds them to Chromium as if they came from a window of its own.

This is why some things a browser normally gets for free are missing: Chromium's popups (`<select>` lists), cursor changes, context menus and file choosers all expect a native window, and each has to be carried over the protocol by hand. See *Current limits* in the top-level README.

## What Chromium does not do here

- It does not decide what an app or document is shown by. It reports and steps back.
- It does not make the requests of apps. Those go through the shell.
- It does not hold the tab's history. It reports its own position and the shell fits it into the tab's.
