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
- **One connection per tab.** The shell creates a listening socket (a Unix domain socket, which Windows has too) and gives it to the engine as its standard input. Each tab connects and sends `OpenView` first.
- **The lifeline.** The first connection is never used for messages. When it closes, the shell has gone, and the engine exits. No engine is left behind if the shell crashes.
- **The profile** lives in `browser/chromium` among the user's own data ([where that is](#the-profile-and-how-fast-it-paints)). A second browser running at the same time cannot share it and gets a temporary one.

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
| Shell to engine | `Navigate`, `Resize`, `MouseMove`, `MouseLeft`, `MouseButton`, `Wheel`, `Key`, `Traverse`, `Reload`, `Stop`, `SetZoom`, `SetVisible`, `PermissionResponse`, `Edit`, `Find`, `StopFind`, `FilesChosen`, `ExitFullscreen`, `Shutdown` |
| Engine to shell | `Ready`, `Frame`, `UrlChanged`, `TitleChanged`, `LoadStatus`, `LoadFailed`, `HistoryChanged`, `Favicon`, `Request`, `AppDocument`, `OpenTab`, `PermissionRequest`, `Cursor`, `Status`, `ContextMenu`, `Download`, `Found`, `ChooseFiles`, `Fullscreen`, `Crashed` |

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

On macOS the engine copies each frame into an IOSurface and passes the shell a right to it over a Mach port, so the pixels are not sent through the socket. The shell only accepts surfaces from the engine process it started. Where there is no surface service (Linux, Windows, and some tests) the pixels go over the connection instead.

Chromium paints in software here, and each frame is copied once. Painting on the GPU straight into a shared surface is not built.

## Input

The shell owns the window, so it gets every key press and pointer move. When the tab shows a web page it translates them into `MouseMove`, `MouseButton`, `Wheel` and `Key` and sends them on. The engine feeds them to Chromium as if they came from a window of its own.

Chromium has no window of its own here, so what a browser normally gets from one is carried over the protocol by hand, a piece at a time:

| What the page needs | How it gets it |
| --- | --- |
| The list of a `<select>` | Chromium paints the list apart from the page. The engine keeps that picture and lays it over each frame of the page, where Chromium says the list is, before the frame goes to the shell. The shell sees only frames. |
| The pointer's shape | `Cursor`, when the shape changes. The shell sets it on the page area. |
| Where a link goes | `Status` carries the address of the link under the pointer. The shell shows it in the page's corner, and uses it to open a link pressed with the command key in a tab behind. |
| The menu of the other mouse button | Chromium's own menu is emptied, so it never shows. `ContextMenu` says what was pressed on (a link, an image, selected text, a field) and the shell draws the menu. What the menu does goes back as `Edit`, or is done by the shell (a new tab, the clipboard). |
| Saving a file | The engine picks a free name in Downloads (or the folder `--downloads` names) and reports progress as `Download`. The shell lists the files under the page. |
| Find | `Find` and `StopFind`; `Found` says how many matches there are and which is current. |
| Choosing files | `ChooseFiles` asks, the shell shows the system's chooser, `FilesChosen` answers. Choosing none is an answer. |
| Full screen | `Fullscreen` says the page went in or came out; the shell makes the window full screen and takes its bar away. Escape sends `ExitFullscreen`. |
| A page that fails to load | `LoadFailed` with Chromium's name for why. The shell shows its own page saying so in words, with a button to try again. |

Printing and a page's own alerts are not carried yet. See [Current limits](limits.md).

## What Chromium does not do here

- It does not decide what an app or document is shown by. It reports and steps back.
- It does not make the requests of apps. Those go through the shell.
- It does not hold the tab's history. It reports its own position and the shell fits it into the tab's.

## The profile, and how fast it paints

The web engine is a separate workspace and process. One `browser-chromium` process serves every tab, because Chromium keeps one profile (cookies, cache, what sites have stored) and allows one process to a profile: a site signed in to in one tab is signed in to in the next, and stays so between runs. The shell starts it with a listening socket as its standard input and opens one connection for each tab's view; input goes out and page state comes back over it. The first connection carries nothing: it is how the engine knows the shell is still there. The profile is kept in `browser/chromium` under the system's folder for a user's data (`~/.local/share` on Linux, `~/Library/Application Support` on macOS, `%LOCALAPPDATA%` on Windows; `BROWSER_PROFILE_DIR` names another). A second browser running at the same time cannot share it and gets one of its own that lasts only as long as it runs.

Cookies and the other things Chromium keeps secret in the profile are locked with a key that the system keeps, as in any Chromium browser:

| System | Where the key is |
| --- | --- |
| Linux | In the desktop's keyring (GNOME Keyring or KWallet), which may ask for its password. On a desktop without one, Chromium uses its stand-in key. |
| macOS | In the keychain. macOS asks once whether `browser-chromium` may use the key (*Chromium Safe Storage*), and asks again after the engine is rebuilt, since an unsigned program that has changed is a new one to the keychain. |
| Windows | In the profile, encrypted by Windows for the user's account. Windows asks nothing. |

On Linux and macOS, a profile that lasts only as long as a run, and any run with `BROWSER_MOCK_KEYCHAIN` set, uses Chromium's stand-in key, which protects nothing and asks nothing: that is what the tests use.

Chromium paints each view off screen. On macOS the engine copies every frame into a surface it hands to the shell as a Mach port right, and the shell puts it on screen; the shell only accepts surfaces from the engine process it started. Without a surface service (Linux, Windows, and the tests' pixel mode) each frame's pixels go over the connection. At a 2200x1420 page, debug build, a full-page animation runs at 60 frames per second either way, which is the rate Chromium is asked to paint at (`cargo test --test probe -- --ignored --nocapture` in `engines/chromium`).
