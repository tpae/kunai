# Smoothness

What a person sees while a page of the web app loads, and how it moves, in
Chromium. `scripts/smooth.sh` measures it, and gate `s17` of `scripts/verify.sh`
and CI run it. What is built is in [SPEC.md](../SPEC.md) under "The web app",
and why in D402 to D414 of [DECISIONS.md](../DECISIONS.md).

Session 17 changed this. In short: a refresh of your own pin showed the page for
nobody, then everything else at once. Now it shows the outline of your pin and
then the pin, and nothing on any page moves. No page can be read later than before
by a frame or more, and own pins are read earlier.
One page is later on purpose: somebody else's pin, for a browser with a key.

## How it is measured

- Nine pages, each in a window of 1440 by 900 and one of 390 by 844, dark and
  light, with a warm and an emptied cache: 72 rows. The processor is slowed four
  times. The server is on the same machine.
- The owner has eight pins, one favorite, one saved link, a name, and on a wide
  window the details open.
- **Looks** (`smooth.sh looks`): each page is refreshed while it is open, and
  every frame until two seconds after the start is looked at, about one each 16 ms.
  - *Frames that differ*: how many different pictures there were from the first
    paint on. One means that nothing changed. A fade counts once, since its
    steps change nothing but opacity.
  - *Changes*: elements that could be seen and then not, or the other way round.
    An outline that gives way to what it stands for counts, row by row, and that
    is most of what is left.
  - *Layout shift*: the browser's own number, added up.
  - It fails when the signed-out sidebar or the "private" page is seen by a
    browser with the pin's key, when something is shown and taken away or put in
    and taken out, when a list is built twice, on any layout shift, and on an
    animation of anything but `opacity` and `transform` or longer than 220 ms.
- **Pieces** (also `smooth.sh looks`): a page is sent in two pieces, cut before
  each of its elements in turn, and nothing that was painted may move.
- **Motion** (`smooth.sh motion`): each kind of motion is done once with the
  processor slowed. A frame is missed when the animation's own clock went on by
  more than one step between two frames. From page to page the browser's trace
  says which frames were drawn.
- **Times** (`smooth.sh times`): the same page from the code of before and from
  this one, in turn, two browsers each. *Readable* is when the content that the
  page is for was there, at least half opaque; the middle one of 16 loads or
  more. A program against itself differs by 4 to 8 ms this way, so later by less
  than a frame (17 ms) or a twentieth counts as the same. Dark and light are
  judged together.

Not counted: what the page's own parser brings in, words that get longer to the
right, and a box that ends lower because something was put under all of it.

## Before and after

Each cell is the range over dark, light, warm and cold. Before is the code of
session 16 (`f06c15ea`). Both readable columns were measured on the same day, in turn. Every row:
[before.json](bench/session-17/before.json),
[after-looks.json](bench/session-17/after-looks.json),
[after-times.json](bench/session-17/after-times.json).

| Page | Window | Frames that differ | | Changes after first paint | | Layout shift | | Readable, ms | |
|---|---|---|---|---|---|---|---|---|---|
| | | before | after | before | after | before | after | before | after |
| home | wide | 6 to 7 | 4 | 51 to 54 | 53 | 0.0008 | 0 | 108 to 144 | 104 to 156 |
| home | phone | 2 | 1 | 2 | 0 | 0 | 0 | 100 to 112 | 95 to 116 |
| text | wide | 10 to 14 | 6 to 8 | 224 to 260 | 164 | 0.0038 to 0.004 | 0 | 474 to 536 | 421 to 474 |
| text | phone | 6 to 7 | 3 | 49 to 51 | 40 | 0.0041 to 0.0054 | 0 | 428 to 468 | 407 to 444 |
| folder | wide | 9 to 11 | 6 to 7 | 238 to 240 | 180 | 0.036 | 0 | 428 to 457 | 374 to 383 |
| folder | phone | 6 to 8 | 3 to 4 | 91 | 82 | 0.0109 | 0 | 376 to 414 | 327 to 376 |
| repository | wide | 11 to 13 | 7 to 8 | 330 to 462 | 208 | 0.0965 to 0.0991 | 0 | 443 to 483 | 394 to 444 |
| repository | phone | 8 to 10 | 6 | 91 | 82 | 0.0109 | 0 | 443 to 456 | 397 to 438 |
| pins | wide | 8 | 4 | 382 to 392 | 175 | 0.0008 | 0 | 314 to 345 | 309 to 348 |
| pins | phone | 6 | 2 to 3 | 217 to 243 | 123 | 0 | 0 | 280 to 301 | 281 to 308 |
| account | wide | 6 to 8 | 5 | 105 to 107 | 120 | 0.0624 | 0 | 353 to 386 | 357 to 381 |
| account | phone | 6 | 3 | 89 | 65 | 0.5266 to 0.5277 | 0 | 301 to 321 | 300 to 312 |
| link, stranger | wide | 2 to 3 | 1 | 2 to 4 | 0 | 0 | 0 | 88 to 120 | 92 to 136 |
| link, stranger | phone | 2 to 3 | 1 to 2 | 2 | 0 to 8 | 0 | 0 | 88 to 112 | 92 to 124 |
| link, with a key | wide | 8 to 9 | 7 to 8 | 54 to 56 | 54 to 94 | 0.0008 | 0 | 104 to 128 | 108 to 128 |
| link, with a key | phone | 5 | 2 | 6 to 8 | 1 | 0 | 0 | 88 to 108 | 80 to 124 |
| somebody else's pin | wide | 5 to 7 | 4 to 5 | 49 to 173 | 89 | 0.0008 | 0 | 100 to 120 | 388 to 408 |
| somebody else's pin | phone | 2 to 3 | 2 to 3 | 2 to 4 | 19 | 0 | 0 | 84 to 112 | 346 to 388 |

- **Somebody else's pin** is the page that is later, for a browser with a key. The
  server's page says at once that the pin is private, and a browser with a key now
  tries the key first. For a browser without one it is as before.
- A share link opened by a stranger is painted once, as before. In one of its eight
  rows, on a phone with an empty cache, the first paint came before the end of the page was there, and the
  bar at the bottom followed a frame later. Nothing moved for it.

Later or earlier than before, in ms (dark and light together, processor slowed four times):

| Page | Wide, warm | Wide, cold | Phone, warm | Phone, cold |
|---|---:|---:|---:|---:|
| home | +8 | +4 | -4 | +4 |
| text | -47 | -47 | -11 | -14 |
| folder | -52 | -72 | -35 | -25 |
| repository | -38 | -78 | -10 | -25 |
| pins | +13 | -2 | 0 | +4 |
| account | +3 | -5 | +2 | -20 |
| link, stranger | +4 | +12 | +4 | +8 |
| link, with a key | +4 | 0 | -4 | +12 |
| somebody else's pin | +288 | +287 | +282 | +276 |

The pages that could be read at the first paint already, home and the share
links, are up to 12 ms later here, and the list of pins 13 ms on a wide window.
That is within a frame, and close to what a program differs from itself, but most of the signs point one
way: a few milliseconds are probably real, and not slowed they would be about a quarter of that.

## Motion

Three durations and two curves, as custom properties at the top of
`style.css`: `--quick` 100 ms, `--mid` 160 ms, `--slow` 220 ms, `--arrive`,
`--leave`. With the processor slowed four times:

| What | Longest, ms | Frames | Missed | First frame after, ms |
|---|---:|---:|---:|---:|
| The sidebar shuts | 220 | 14 | 0 | 17 |
| The sidebar opens | 220 | 14 | 0 | 50 |
| The details open | 220 | 14 | 0 | 17 |
| The details shut | 220 | 19 | 0 | 17 |
| The share panel opens | 160 | 10 | 0 | 33 |
| A new link takes its place | 160 | 13 | 0 | 17 |
| A link is revoked and the others close up | 160 | 15 | 0 | 17 |
| The share panel shuts | 100 | 6 | 0 | 17 |
| A button is pressed | 220 | 39 | 0 | 17 |
| The menu opens | 160 | 10 | 0 | 17 |
| The menu shuts | 100 | 5 | 0 | 17 |
| The search box opens | 160 | 10 | 0 | 33 |
| The search box shuts | 100 | 6 | 0 | 17 |
| The theme is switched | 100 | 11 | 0 | 17 |
| The branches open | 160 | 10 | 0 | 17 |
| The branches shut | 100 | 5 | 0 | 17 |
| A star is set | 160 | 13 | 0 | 33 |
| A link is copied | 160 | 9 | 0 | 17 |
| On a phone the sheet opens | 220 | 15 | 0 | 33 |
| On a phone the sheet shuts | 220 | 13 | 0 | 17 |
| From page to page | 220 | 35 | 0 | |

With reduced motion on there is no animation in any of these, and a page changes
without a transition.

## What each page loads, and when

| Page | Scripts, asked for in the head | WebAssembly | Then |
|---|---|---|---|
| Every page | `theme.js` before the first paint; `app.js`, `shell.js`, `ui.js`, `kunai.js`, `book.js`, `panel.js`, `kunai_wasm.js` | See below | |
| Home | `compose.js`, `account.js`, `phrase.js` | `kunai_wasm` at once, key or not: the first pin makes one | `folder.js` when files are added |
| Your pin | `pin.js`, `fork.js`, `repo.js` | `kunai_wasm` at once | `kunai_render_wasm` when there is a text to show; `edit.js` when Edit is pressed |
| List of pins, account | `account.js`, `phrase.js` | `kunai_wasm` with a key; none without | |
| Share link, with a key or not | `pin.js`, `fork.js`, `repo.js` | `kunai_wasm`, to check the signatures; the text is on the page before | |

`kunai_wasm_bg.wasm` (2.2 MB) is asked for as soon as `app.js` runs, 12 to 50 ms after the scripts on this
machine without slowing. It is compiled while it downloads, its SHA-256 is compared with
the one the page names, and only then does anything in it run.

**Fonts.** Two, asked for in the head, with `font-display: optional`: a font
that is not there in time is not swapped in later. On a warm cache both are there for the first
paint. On a cold one the page may be in the system's fonts until the next page, and does not move.

## Before and after

Each cell is the range over dark, light, warm and cold. Before is the code of
session 16 (`f06c15ea`). Both readable columns were measured on the same day, in turn. Every row:
[before.json](bench/session-17/before.json),
[after-looks.json](bench/session-17/after-looks.json),
[after-times.json](bench/session-17/after-times.json).

| Page | Window | Frames that differ | | Changes after first paint | | Layout shift | | Readable, ms | |
|---|---|---|---|---|---|---|---|---|---|
| | | before | after | before | after | before | after | before | after |
| home | wide | 6 to 7 | 4 | 51 to 54 | 53 | 0.0008 | 0 | 108 to 144 | 104 to 156 |
| home | phone | 2 | 1 | 2 | 0 | 0 | 0 | 100 to 112 | 95 to 116 |
| text | wide | 10 to 14 | 6 to 8 | 224 to 260 | 164 | 0.0038 to 0.004 | 0 | 474 to 536 | 421 to 474 |
| text | phone | 6 to 7 | 3 | 49 to 51 | 40 | 0.0041 to 0.0054 | 0 | 428 to 468 | 407 to 444 |
| folder | wide | 9 to 11 | 6 to 7 | 238 to 240 | 180 | 0.036 | 0 | 428 to 457 | 374 to 383 |
| folder | phone | 6 to 8 | 3 to 4 | 91 | 82 | 0.0109 | 0 | 376 to 414 | 327 to 376 |
| repository | wide | 11 to 13 | 7 to 8 | 330 to 462 | 208 | 0.0965 to 0.0991 | 0 | 443 to 483 | 394 to 444 |
| repository | phone | 8 to 10 | 6 | 91 | 82 | 0.0109 | 0 | 443 to 456 | 397 to 438 |
| pins | wide | 8 | 4 | 382 to 392 | 175 | 0.0008 | 0 | 314 to 345 | 309 to 348 |
| pins | phone | 6 | 2 to 3 | 217 to 243 | 123 | 0 | 0 | 280 to 301 | 281 to 308 |
| account | wide | 6 to 8 | 5 | 105 to 107 | 120 | 0.0624 | 0 | 353 to 386 | 357 to 381 |
| account | phone | 6 | 3 | 89 | 65 | 0.5266 to 0.5277 | 0 | 301 to 321 | 300 to 312 |
| link, stranger | wide | 2 to 3 | 1 | 2 to 4 | 0 | 0 | 0 | 88 to 120 | 92 to 136 |
| link, stranger | phone | 2 to 3 | 1 to 2 | 2 | 0 to 8 | 0 | 0 | 88 to 112 | 92 to 124 |
| link, with a key | wide | 8 to 9 | 7 to 8 | 54 to 56 | 54 to 94 | 0.0008 | 0 | 104 to 128 | 108 to 128 |
| link, with a key | phone | 5 | 2 | 6 to 8 | 1 | 0 | 0 | 88 to 108 | 80 to 124 |
| somebody else's pin | wide | 5 to 7 | 4 to 5 | 49 to 173 | 89 | 0.0008 | 0 | 100 to 120 | 388 to 408 |
| somebody else's pin | phone | 2 to 3 | 2 to 3 | 2 to 4 | 19 | 0 | 0 | 84 to 112 | 346 to 388 |

- **Somebody else's pin** is the page that is later, for a browser with a key. The
  server's page says at once that the pin is private, and a browser with a key now
  tries the key first. For a browser without one it is as before.
- A share link opened by a stranger has not changed.

Later or earlier than before, in ms (dark and light together, processor slowed four times):

| Page | Wide, warm | Wide, cold | Phone, warm | Phone, cold |
|---|---:|---:|---:|---:|
| home | +8 | +4 | -4 | +4 |
| text | -47 | -47 | -11 | -14 |
| folder | -52 | -72 | -35 | -25 |
| repository | -38 | -78 | -10 | -25 |
| pins | +13 | -2 | 0 | +4 |
| account | +3 | -5 | +2 | -20 |
| link, stranger | +4 | +12 | +4 | +8 |
| link, with a key | +4 | 0 | -4 | +12 |
| somebody else's pin | +288 | +287 | +282 | +276 |

The pages that could be read at the first paint already, home and the share
links, are up to 12 ms later here, and the list of pins 13 ms on a wide window.
That is within a frame, and close to what a program differs from itself, but most of the signs point one
way: a few milliseconds are probably real, and not slowed they would be about a quarter of that.
