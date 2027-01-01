# Moving a running app to better code

A large app (256 KiB or more) seen for the first time starts on the code of Winch, Wasmtime's quick compiler. Cranelift, the thorough one, compiles the app meanwhile. Before this experiment its code was used only from the next start. The experiment moves the app to Cranelift's code while the app runs, and compares that with starting the app again and replaying its session.

The result: moving works. It holds the app up for about 0.6 ms with a small state and 19 ms with 64 MiB, where a replay held it up for 0.8 to 2.2 seconds.

**It has since been built in**, and [Starting an app fast](../../starting-fast.md#moving-a-running-app-to-better-code) describes it as it is now. This page is the record of the experiment: what was tried and measured before that. `platform_host::code::move_running_apps(false)` turns it off, for measuring.

## How to run it

```sh
(cd docs/experiments/moving-to-better-code/notes && cargo build --release --target wasm32-wasip2)
cargo build --release -p platform-host --examples
docs/experiments/moving-to-better-code/measure.py modes     # also: state, history
target/release/examples/opening <app.wasm>...
cargo test -p platform-host --release --test moving
```

Every number here is from a release build on 2027-01-01, with Wasmtime 52.0.1 and Rust 1.100.0, on a four-core x86-64 Linux container (Xeon, 2.3 GHz). Cells are the median of three runs, with the lowest and highest in brackets. No number is from a Mac.

`notes` is the app measured: 5.2 MB, with a Markdown reader, a regular expression engine, an SQL parser and a script interpreter. One press of its "Work" button uses all four. After a run the app shows a sum over everything it did and holds, and that sum was the same every way.

## Step 1: moving the state

**Design.** An app runs only while the browser calls it. Between two calls nothing of it is on a stack, so its state is its memory and its changing globals. That is why no function needs a slot to be called through, as the Zane compiler's tiered builds have: the whole app changes over at once.

1. `movable` (`crates/platform-host/src/movable.rs`) adds a small module to the app, which reads and writes the memory and globals. Both compilers are given the app with that module in it.
2. The app starts on Winch's code.
3. When Cranelift is done, its thread makes a second copy of the app on the new code and grows the copy's memory to the size the app has.
4. The copy arrives in the app's queue like an event, so it is dealt with between two calls. The memory is copied once, straight from one to the other, and then the globals.
5. The browser's own record of the app (requests in flight, the session, the clock) is handed over as it is. The old copy is dropped.

If a step fails, the app stays on Winch's code.

**Results.** `measure.py modes`: 256 KiB of notes and 3000 presses, one after the other. Times are in milliseconds from the start.

| | first page | 1000 presses | 3000 presses | held up | a press before | a press after |
| --- | --- | --- | --- | --- | --- | --- |
| Stay on Winch's code (as it was) | 399 (398–409) | 2172 (2118–2291) | 5320 (5236–5379) | – | 1.48 | – |
| Replay on Cranelift's | 393 (393–398) | 2104 (2046–2226) | 4757 (4673–4771) | 844 (818–906) | 1.44 | 0.73 |
| **Move to Cranelift's** | 426 (426–434) | 2149 (2145–2264) | 3931 (3901–3985) | **0.51 (0.51–0.57)** | 1.45 | 0.74 |
| Wait for Cranelift | 1682 (1670–1694) | 2433 (2406–2446) | 3977 (3937–4031) | – | – | 0.72 |

The move came 2.5 s after the start. Cranelift takes 1.6 s for this app with the machine to itself, and longer beside an app that is busy.

## Step 2: what each way's pause depends on

A replay takes longer the more the app has been told (`measure.py history`):

| | held up, ms |
| --- | --- |
| After 1500 presses | 1086 (1079–1096) |
| After 3000 presses | 2186 (2176–2202) |

A session is also given up at 4 MiB, after which there is nothing to replay.

A move takes longer the more memory the app has (`measure.py state`). Most of the first version's pause went on memory the machine had not yet given the new copy, so the copy's memory is now touched beforehand, on Cranelift's thread (the last column is from before that, and can no longer be measured):

| notes held | held up, ms | without touching it first |
| --- | --- | --- |
| 1 MiB | 0.69 (0.69–0.73) | 1.60 (1.54–1.66) |
| 8 MiB | 2.59 (2.43–2.59) | 5.08 (5.02–5.36) |
| 64 MiB | 17.5 (17.4–17.7) | 33.5 (32.5–33.5) |

## Step 3: what it costs

`opening`, in milliseconds. "Opened" is the app with the added module.

| app | size | added | opening | Winch | Winch, opened | Cranelift | Cranelift, opened |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `notes` | 5.2 MB | 922 B | 32 | 359 | 357 | 1612 | 1641 |
| `tracker_board` | 183 KB | 922 B | 1.0 | 15 | 15 | 65 | 68 |
| `counter_rs` | 101 KB | 922 B | 0.6 | 12 | 12 | 39 | 40 |

- The first page comes about 30 ms later for `notes`, because the app is read through once before it is compiled.
- While the state is copied, the app's memory is there twice.

With moving, a small app could start on Winch's code too, since it would not stay there. For the tracker's list that is 15 ms of compiling before the first page and not 65.

## Step 4: what the tests found

`crates/platform-host/tests/moving.rs` moves real apps and goes on using them. A counter keeps its count. A request made before the move is answered after it. An app that crashes after the move is stopped. A TinyGo app is moved as well (run with `--ignored`).

An app that prints was at first never moved. It keeps its standard output open and knows it by a number that Wasmtime holds, outside the app's memory. The move now opens the same streams in the same order in the new copy, which gives them the same numbers.

`tests/apps.rs` gave the same result with the experiment on and off: 25 passed and one failed. The one, `an_app_says_what_starting_and_each_call_cost_and_where_its_time_went`, fails at the same line without this change. It expects a call that never ends to last 4 seconds, and here it is stopped after 1.5.

## Step 5: as it was built in

The version that was built in was measured again on the same machine. The first measurements had left something out: the app also waited while the old copy's memory was given back, which took another 1.2 ms with a small state and 6 ms with 64 MiB. That is now done on a thread of its own, and the figures here count everything the app waits for.

| notes held | held up, ms |
| --- | --- |
| 256 KiB (five runs of 3000 presses) | 0.63 (0.56–1.02) |
| 1 MiB | 0.84 (0.83–0.92) |
| 8 MiB | 2.89 (2.80–3.03) |
| 64 MiB | 18.5 (17.5–18.9) |

The 3000 presses were done after 3913 ms (3849–3965).

## Not built: changing Wasmtime

Pointing the running app's functions at the new code inside Wasmtime would leave the memory where it is. What it could save is the pause above, once for each large app: half a millisecond to 19 ms. It would need a changed copy of Wasmtime, redone at each upgrade, in which both compilers' code can run in one engine. The pause is too short to be worth that.

## What remains

- **Try it in the browser.** It was run through `platform-host` on Linux, and in the `browser-app` process, without the macOS sandbox. It has not been seen in Cambrian's window or on a Mac.
- **The 256 KiB limit** for starting on Winch's code could be much lower, and should be measured again on a Mac.
