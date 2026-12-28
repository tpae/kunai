# Smoothness

What a person sees while a page loads, measured in Chromium with
`tests/browser/s17-smooth.cjs`. Each page is refreshed while it is open, with
the processor slowed four times, in a window of 1440 by 900 and one of 390 by
844, dark and light, with the browser's cache warm and emptied, three times
each: 216 loads. The owner has eight pins, one favorite, one saved link, a name,
and the details open on a wide window. The server is on the same machine.

- **Frames that differ**: how many different pictures there were from the first
  paint until two seconds after the start. One means that nothing changed. Every
  frame of the browser is looked at, about one each 16 ms.
- **Changes**: elements that could be seen and then not, or the other way round.
- **Layout shift**: the browser's own number, added up.
- **Readable**: when the content that the page is for was there, at least half
  opaque. The middle one of three loads.

## Before

The code of session 16 (`f06c15ea`). Each cell is the range over dark, light,
warm and cold; every single row is in [bench/session-17/before.json](bench/session-17/before.json).

| Page | Window | Frames that differ | Changes after first paint | Layout shift | First paint, ms | Readable, ms |
|---|---|---|---|---|---|---|
| home | wide | 6 to 7 | 51 to 54 | 0.0008 | 96 to 116 | 96 to 116 |
| home | phone | 2 | 2 | 0 | 84 to 108 | 84 to 108 |
| text | wide | 10 to 14 | 224 to 260 | 0.0038 to 0.004 | 100 to 120 | 416 to 474 |
| text | phone | 6 to 7 | 49 to 51 | 0.0041 to 0.0054 | 88 to 96 | 384 to 395 |
| folder | wide | 9 to 11 | 238 to 240 | 0.036 | 100 to 116 | 416 to 477 |
| folder | phone | 6 to 8 | 91 | 0.0109 | 96 to 116 | 359 to 397 |
| repository | wide | 11 to 13 | 330 to 462 | 0.0965 to 0.0991 | 92 to 100 | 406 to 490 |
| repository | phone | 8 to 10 | 91 | 0.0109 | 84 to 104 | 391 to 433 |
| pins | wide | 8 | 382 to 392 | 0.0008 | 92 to 112 | 306 to 348 |
| pins | phone | 6 | 217 to 243 | 0 | 84 to 100 | 299 to 334 |
| account | wide | 6 to 8 | 105 to 107 | 0.0624 | 88 to 124 | 371 to 402 |
| account | phone | 6 | 89 | 0.5266 to 0.5277 | 88 to 108 | 323 to 373 |
| link, stranger | wide | 2 to 3 | 2 to 4 | 0 | 100 to 120 | 100 to 120 |
| link, stranger | phone | 2 to 3 | 2 | 0 | 84 to 108 | 84 to 108 |
| link, with a key | wide | 8 to 9 | 54 to 56 | 0.0008 | 100 to 128 | 100 to 128 |
| link, with a key | phone | 5 | 6 to 8 | 0 | 100 to 112 | 100 to 112 |
| somebody else's pin | wide | 5 to 7 | 49 to 173 | 0.0008 | 104 to 116 | 104 to 116 |
| somebody else's pin | phone | 2 to 3 | 2 to 4 | 0 | 88 to 104 | 88 to 104 |

The test fails on this code: the signed-out sidebar shows on every page with a
key, the "private" page on every own pin, the lists of the sidebar are built up
to three times, and parts of the page are shown and taken away again.
