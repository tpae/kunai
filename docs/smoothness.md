# Smoothness

What a person sees while a page of the web app loads, and how it moves, in
Chromium. `scripts/smooth.sh` measures it, and gate `s17` of `scripts/verify.sh`
and CI run it. What is built is in [SPEC.md](../SPEC.md) under "The web app",
and why in D402 to D414 and D418 of [DECISIONS.md](../DECISIONS.md).

Session 17 made the pages smooth: a refresh of your own pin shows its outline and
then the pin, and nothing on any page moves. Session 18 cut the interface down.
There is less to load and to draw, and the numbers below compare it with the app
of before that.

## How it is measured

- Nine pages, each in a window of 1440 by 900 and one of 390 by 844, dark and
  light, with a warm and an emptied cache: 72 rows. The processor is slowed four
  times. The server is on the same machine.
- The owner has six pins, all made by the CLI, so that both programs show the same.
- **Looks** (`smooth.sh looks`): each page is refreshed while it is open, and
  every frame until two seconds after the start is looked at, about one each 16 ms.
  - *Frames that differ*: how many different pictures there were from the first
    paint on. One means that nothing changed. A fade counts once, since its
    steps change nothing but opacity.
  - *Changes*: elements that could be seen and then not, or the other way round.
    An outline that gives way to what it stands for counts, row by row, and that
    is most of what is left.
  - *Layout shift*: the browser's own number, added up.
  - It fails when the signed-out bar or the "private" page is seen by a
    browser with the pin's key, when something is shown and taken away or put in
    and taken out, when a list is built twice, on any layout shift, and on an
    animation of anything but `opacity` and `transform` or longer than 220 ms.
- **Pieces** (also `smooth.sh looks`): a page is sent in two pieces, cut before
  each of its elements in turn, and nothing that was painted may move.
- **Motion** (`smooth.sh motion`): each kind of motion is done once with the
  processor slowed. A frame is missed when the animation's own clock went on by
  more than one step between two frames. From page to page, and while a new pin
  is encrypted and signed, the page's own thread is busy with something else: there
  the browser's trace says which frames were drawn.
- **Times** (`smooth.sh times`): the same page from the code of before and from
  this one, in turn, two browsers each. *Readable* is when the content that the
  page is for was there, at least half opaque; the middle one of 16 loads or
  more. A program against itself differs by 4 to 8 ms this way, so later by less
  than a frame (17 ms) or a twentieth counts as the same. Dark and light are
  judged together.

Not counted: what the page's own parser brings in, words that get longer to the
right, and a box that ends lower because something was put under all of it.

## Before and after

Each cell is the range over dark, light, warm and cold. Before is the last commit
with the sidebar (`02436723`). Both readable columns were measured on the same day, in turn;
the looks before are those of session 17. Every row:
[the looks of before](bench/session-17/after-looks.json),
[the looks now](bench/session-18/after-looks.json),
[the times](bench/session-18/after-times.json).

| Page | Window | Frames that differ, before | now | Changes after first paint, before | now | Layout shift now | Readable in ms, before | now |
|---|---|---|---|---|---|---|---|---|
| home | wide | 4 | 1 | 53 | 0 | 0 | 156 to 192 | 124 to 148 |
| home | phone | 1 | 1 | 0 | 0 | 0 | 128 to 176 | 128 to 156 |
| text | wide | 6 to 8 | 2 | 164 | 41 | 0 | 478 to 540 | 389 to 419 |
| text | phone | 3 | 2 | 40 | 41 | 0 | 471 to 537 | 386 to 427 |
| folder | wide | 6 to 7 | 3 | 180 | 52 | 0 | 453 to 479 | 357 to 385 |
| folder | phone | 3 to 4 | 3 | 82 | 52 | 0 | 447 to 503 | 359 to 400 |
| repository | wide | 7 to 8 | 3 | 208 | 56 | 0 | 482 to 556 | 343 to 395 |
| repository | phone | 6 | 3 | 82 | 56 | 0 | 480 to 501 | 345 to 374 |
| pins | wide | 4 | 2 | 175 | 52 | 0 | 336 to 355 | 298 to 312 |
| pins | phone | 2 to 3 | 2 | 123 | 52 | 0 | 341 to 363 | 305 to 322 |
| account | wide | 5 | 2 | 120 | 47 | 0 | 408 to 476 | 325 to 371 |
| account | phone | 3 | 2 | 65 | 47 | 0 | 376 to 410 | 314 to 339 |
| link, stranger | wide | 1 | 1 | 0 | 0 | 0 | 108 to 136 | 88 to 112 |
| link, stranger | phone | 1 to 2 | 1 | 0 to 8 | 0 | 0 | 100 to 132 | 88 to 108 |
| link, with a key | wide | 7 to 8 | 1 | 54 to 94 | 0 | 0 | 116 to 144 | 88 to 112 |
| link, with a key | phone | 2 | 1 | 1 | 0 | 0 | 112 to 160 | 104 to 124 |
| somebody else's pin | wide | 4 to 5 | 2 | 89 | 19 | 0 | 400 to 476 | 324 to 358 |
| somebody else's pin | phone | 2 to 3 | 2 | 19 | 19 | 0 | 362 to 396 | 310 to 326 |

Later (+) or earlier (-) than before, in ms, the mean of dark and light, processor slowed four times:

| Page | Wide, warm | Wide, cold | Phone, warm | Phone, cold |
|---|---:|---:|---:|---:|
| home | -36 | -50 | -6 | -14 |
| text | -110 | -105 | -98 | -100 |
| folder | -103 | -83 | -104 | -95 |
| repository | -155 | -130 | -132 | -128 |
| pins | -39 | -49 | -38 | -42 |
| account | -88 | -96 | -71 | -65 |
| link, stranger | -22 | -26 | -18 | -22 |
| link, with a key | -26 | -30 | -16 | -32 |
| somebody else's pin | -97 | -80 | -67 | -64 |

- **Somebody else's pin** is later than a share link for a browser with a key: it
  tries the key before it says that the pin is private. For a browser without one it is not.
- The numbers from before session 17 are in [before.json](bench/session-17/before.json)
  and [after-times.json](bench/session-17/after-times.json).

## Motion

Three durations and two curves, as custom properties at the top of
`style.css`: `--quick` 100 ms, `--mid` 160 ms, `--slow` 220 ms, `--arrive`,
`--leave`. With the processor slowed four times:

| What | Longest, ms | Frames | Missed | First frame after, ms |
|---|---:|---:|---:|---:|
| The links open | 160 | 9 | 0 | 17 |
| A new link takes its place | 160 | 10 | 0 | 17 |
| A question is asked in place | 160 | 9 | 0 | 17 |
| A link is revoked and the others close up | 160 | 16 | 0 | 17 |
| The links shut | 100 | 5 | 0 | 17 |
| A button is pressed | 160 | 18 | 0 | 17 |
| The theme is switched | 100 | 4 | 0 | 17 |
| A link is there and copied | 220 | 27 | 0 | 17 |
| From the list to a pin | 220 | 34 | 0 | |

With reduced motion on there is no animation in any of these, and a page changes
without a transition.

## What each page loads, and when

| Page | Scripts, asked for in the head | WebAssembly | Then |
|---|---|---|---|
| Every page | `theme.js` before the first paint; `app.js`, `shell.js`, `ui.js`, `kunai.js`, `book.js`, `kunai_wasm.js` | See below | |
| Home | `compose.js` | `kunai_wasm` at once, key or not: the first pin makes one | `folder.js` when files are added |
| Your pin | `pin.js`, `repo.js` | `kunai_wasm` at once | `kunai_render_wasm` when there is a text to show |
| List of pins | `pins.js` | `kunai_wasm` with a key; none without | |
| Account, sign in | `account.js` | `kunai_wasm` with a key; none without | |
| Share link, with a key or not | `pin.js`, `repo.js` | `kunai_wasm`, to check the signatures; the text is on the page before | |

`kunai_wasm_bg.wasm` (1.7 MB; 2.2 MB before) is asked for as soon as `app.js` runs. It is
compiled while it downloads, its SHA-256 is compared with the one the page names, and only
then does anything in it run. The style sheet is 33 KB, from 85.

**Fonts.** Two, asked for in the head, with `font-display: optional`: a font
that is not there in time is not swapped in later. On a warm cache both are there for the first
paint. On a cold one the page may be in the system's fonts until the next page, and does not move.
