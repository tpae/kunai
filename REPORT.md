# Kunai iteration 2, session 17: a smooth app

Milestones A to D are done. Branch `claude/epic-fermat-12ekd4`, from `claude/kunai-v1` (`f06c15ea`). Choices are D402 to D414 in [DECISIONS.md](DECISIONS.md); how it is measured and every number is in [docs/smoothness.md](docs/smoothness.md). The report of session 16 is now in [docs/history/reports/session-16.md](docs/history/reports/session-16.md).

Refreshing your own pin shows the outline of your pin and then the pin. The "private" page and the signed-out sidebar are not seen on the way, no page shifts, and your own pins can be read 10 to 78 ms earlier than before (processor slowed four times).

**What you should know first**

1. **Somebody else's pin is later, by about 0.28 s** with the processor slowed four times, for a browser that has a key. It is what the brief asks for: the key is tried first, and "This pin is private" is shown then, once. A browser without a key sees it at once, as before.
2. **Pages that were already readable at the first paint may be a few milliseconds later**: up to 12 ms for home and share links, 13 ms for the list of pins, slowed four times. The test allows a frame (17 ms) or a twentieth, because a program compared with itself differs by 4 to 8 ms. Most signs point the same way, so I take a few milliseconds to be real.
3. **I did not have "Kunai UI: instructions for a new Claude Code session".** It is not in the repository. The look was kept by the rules in the brief and by what the style sheet does.
4. **Only Chromium was run.** Nothing here was seen in Firefox, in Safari or on a real phone.

## The pages, before and after

Nine pages, two windows, dark and light, warm and cold cache, processor slowed four times. Each cell is the range over dark, light, warm and cold; the looks after are four at each of 72 rows, 288 loads.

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

- What still changes after the first paint is, for most of it, an outline giving way to what it stood for, counted row by row. Nothing is shown and then hidden, put in and taken out, or built twice.
- The account page has more changes on a wide window than before (120, was 105 to 107): its outline is new, and counts.
- A stranger's share link is painted once. In one of its eight rows, on a phone with an empty cache, the bar at the bottom came a frame after the text. Nothing moved for it.

Readable later (+) or earlier (-) than before, in ms, dark and light together, 16 loads or more of each:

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

## What the page knows before the first paint

`theme.js`, in the page's head, reads `localStorage`. Two values are new:

| Name | Value | Set | Removed |
| --- | --- | --- | --- |
| `kunai-key` | `only` or `kept`: a key is here, and whether it is kept in another place too | When a key is made or restored | When the key leaves the browser |
| `kunai-rows` | Five digits: rows beside every page, favorites, saved links, pins (9 at the most), and how many digits the count of pins has | When the lists change | With the key |

`kunai-theme`, `kunai-side` and `kunai-rail` were there before. No name, title, address, link, token or key is in any of them, and none says whose key it is. A device whose flag is clear shows the server's page at once. `tests/browser/s17-key.cjs` checks all of this; [the threat model](docs/threat-model.md) says what it tells somebody who can read the browser's storage.

## Motion

Three durations (100, 160, 220 ms) and two curves, at the top of `style.css`. Only `opacity` and `transform` are animated.

| What | How | Longest |
| --- | --- | ---: |
| Page to page | The sidebar and the bars stay, the pane fades, a pin's title goes from its row to the bar | 220 ms |
| Content in place of its outline | Fades, from half opacity, so that it can be read at once | 160 ms |
| The sidebar, the details, the sheet of a phone | Slide and fade; the text beside them moves with them, drawn once in its new place | 220 ms |
| The share panel, menus, branches, search | Fade with a very small scale from where they were opened | 160 ms in, 100 ms out |
| Lists: pins, links, versions, stars | The new one fades in and the others make room; one that goes fades and the others close up | 160 ms |
| The verify row | "Checking…" only after 150 ms, then the result | 160 ms |
| "Copied", a star, a press, a tick, hover | Fade, or a press of a very small scale | 160 ms |
| The theme | A fade of the whole page | 100 ms |
| Waiting | An outline for content, one small square that turns for an action; both only after 150 ms | 220 ms a quarter turn |

With the processor slowed four times, 20 kinds of motion on a page and one from page to page dropped no frame. A kind that misses a frame is done again, up to three times, and fails if it missed in all of them. With reduced motion on there was no animation in any of them.

**In a browser without view transitions between pages** the page changes as it did before: the sidebar is not held, the pane does not fade and the title does not travel. Everything within a page moves all the same. That is by reading the style sheet; no such browser was run.

## Where a rule was hard to keep

- **"The time until content can be read must not get worse", and "the private page is shown then, once".** They cannot both hold for somebody else's pin. The second was followed, and the test lets that one page off by name.
- **"Layout shift is zero."** Four looks at every page found what one had missed: a share link can be painted before its details have come, and then the text moved 150 px aside, in 2 of 13 looks. The code of before did it too. Waiting for the whole page would put off the text on a slow line, so the place of the details is kept instead. A new test cuts a page before each of its elements, 206 cuts, and nothing moves.
- **"No frame is dropped" on a shared machine.** The time between frames says as much about the machine as about the page. The test reads the animation's own clock instead.
- **"No worse than the baseline."** Numbers from one machine mean nothing on another. The gate builds the code of before and loads both in turn.
- **"Nothing animates top or height."** Nothing does. The long lists still *set* `top` and `height` from script, as they did, to draw only the rows in view.
- **Going from pin to pin.** The new page does not have its sidebar at its first frame. The transition holds the old one until it has, for a second at the most.
- **The WebAssembly compiled while it downloads.** The browser cannot check an integrity value on a stream. The bytes are hashed beside it, and nothing in the file runs before the hash is right (D404).
- **Tooltips** are the browser's own `title`s, which a page cannot fade. They were left.

## Changes to tests, and one thing found on the way

- `s5-shell.cjs` now waits, 400 ms at the most, for a menu, the search box, the details and the theme to have finished fading. It looked at the next instant before, when they snapped. What it asks is the same.
- The recorder counts a list that the page's own parser brings in two pieces as built once. It had called that twice for one static list.
- Browsers dropped the transition between pages in 3 of 16 loads, because the script in the head asked for the window's width before there was a style sheet. The style sheet comes first now (D409).

## What was run

| | Result |
| --- | --- |
| Every browser test (`scripts/browser-test.sh`) | 32 runs, all passed |
| `scripts/smooth.sh looks`, four looks at each of 72 rows, and the pages cut in pieces | 9 and 3 checks, all passed |
| `scripts/smooth.sh motion` | 4 checks, all passed |
| `scripts/smooth.sh times`, all 72 rows | Passed; only somebody else's pin is let off |
| `cargo test --workspace` | 574 passed, **1 failed**, 7 ignored |
| `scripts/verify.sh lint`, `scripts/docs-test.sh` | Passed |

**The one that fails is not from this session:** `a_fixture_is_left_as_it_was_by_a_look` in `crates/kunai-cli/tests/stores.rs` fails on `f06c15ea` as well. The `schema-3` fixture holds a block that was uploaded and never published, and the instance deletes those when their day has passed. It passed at 21:41 UTC on 2026-12-28, so the test fails since then on every machine. It needs a fixture without that block, or a test that does not count it. I left it alone: it is your choice, and a check should not be loosened in passing.

**Not run:** Firefox, Safari, real phones, a screen reader (the test checks that there is one live region and that the focus stays), a slow or distant network, and the gates of `scripts/verify.sh` other than `lint` and the parts of `s17`. GitHub's CI has gate `s17` now; I have not seen it run.

## Pictures

In [docs/screens/smooth](docs/screens/smooth): each page in both windows, dark and light, the outlines of six of them, and in `motion` six frames of each of 20 kinds of motion.

- **Looked at myself:** all 48 page pictures, as contact sheets, and 13 of the 20 sequences: the sidebar shutting, the details opening and shutting, from pin to pin, the share panel, the menu, the search box and the branches opening, the theme, a new link, a revoked link, a star, and the sheet of a phone opening.
- **Not looked at:** the sidebar opening, a pressed button, and the shutting of the share panel, the menu, the search box, the branches and the sheet. They passed the test.
- Looking found three faults that no test had: the outlines of the list of pins and of the account on a phone stood 20 to 40 px beside what replaced them. They are fixed.
- "Copied" has no pictures, because a share link can be read in them. In the others the link is covered.
