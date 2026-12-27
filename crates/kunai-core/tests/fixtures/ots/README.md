# Recorded proofs and block headers

- `*.ots`: example files of the `javascript-opentimestamps` package, 0.4.5, from
  npm (`examples/`), as they are there. `a_or_b.sha1.ots` is `sha1/a_or_b.ots`.
  `osdsp.txt.ots` and `a_or_b.sha1.ots` were made by the public calendars and
  are completed; `incomplete`, `two-calendars` and `known-and-unknown-notary`
  are pending.
- `headers.txt`: height, hash and 80-byte header of three Bitcoin blocks. The
  fields are from the public dataset `s3://aws-public-blockchain/v1.0/btc/blocks`
  (parts of 2015-05-28, 2017-05-18 and 2018-05-19), put together again here. The
  double SHA-256 of each is the hash that the dataset has for the block.
  They were not read from a block explorer.
