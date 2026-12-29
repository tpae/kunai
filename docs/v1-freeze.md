# Before the format is called v1

What has to be true first. After the freeze nothing in the format changes except by additions
([SPEC.md, "What v1 names"](../SPEC.md#what-v1-names)), so what is wrong then stays.

| What | State | Who |
| --- | --- | --- |
| **The outside review** of [crypto-review-brief.md](crypto-review-brief.md) | Not begun | The owner sends it, the reviewer answers |
| Question 1: one key for the cipher and for its nonces | Open | The reviewer |
| Question 2: is a checked nonce commitment enough | Open | The reviewer |
| Question 3: the 8-byte public tag of a node key | Open | The reviewer |
| Question 4: a chain of up to 512 HKDFs | Open | The reviewer |
| Question 5: one Ed25519 key for our records and for IPNS | Open | The reviewer |
| **Question 6: random nonces, or synthetic ones** | Open. A yes changes the format, so it has to come before the freeze | The reviewer, then the owner |
| Question 7: rotation of the seed | Open. The names for it are reserved | The reviewer; the owner whether to build it first |
| Question 8: 16 bytes as the handle of a branch's name | Open | The reviewer |
| Question 9: the use of `info` for a value that binds | Open | The reviewer |
| Question 10: signatures beside ours | **Done:** closed in session 16 | |
| Question 11: a name for a quantum-safe key | Open. A name can be reserved before the freeze, for nothing | The reviewer, then the owner |
| **Exactly one signature**, for every reader | **Done:** `a_record_has_exactly_one_signature`; the CLI, the browser, the instance and `fsck` | |
| **The vectors** of every record and every seal, made and read by a second implementation | **Done:** `v2.json`, `v4.json` and `schema4.json`, with records that have to be refused; `gen_vectors.py`, `gen_schema4.py`, `check_v4.py` | |
| The vectors under the name v1, in a directory that never changes | Not done: they get it when the review's changes are in | Whoever does the freeze |
| **A real completed timestamp**, checked by kunai against two sources and by the OpenTimestamps client | **Done:** begun 2026-12-28 17:55 UTC, in Bitcoin block 982043, mined 18:03. blockstream.info and mempool.space agree on it, and the client works out the same Merkle root. Kept as a test: `a_real_proof_of_a_version_leads_to_a_real_block` | |
| **Stores of earlier sessions open**, sessions 8, 14 and 15 | **Done:** in every run of the tests (`crates/kunai-server/tests/fixtures/layout-1`, `crates/kunai-cli/tests/fixtures`) | |
| The same, sessions 9 to 13 | **Done:** read, verified, given a new version and passed by `fsck --read`, once, with `scripts/older-stores.sh` | |
| Stores of sessions 1 to 7 | Refused by name and left as they are: another protocol until session 5, another block store until session 7. None was ever deployed | The owner, if one is to be kept |
| Which older schemas, layouts and migrations v1 goes on reading | Open. The list with what each costs is in the [report of session 16](history/reports/session-16.md#f9-what-kunai-still-reads-and-no-longer-writes) | The owner |
| An instance that strangers have used | Not done. Not a matter of the format, but what is found there may be | The owner |

A line is done when a test or a run shows it, not when it is written down.
