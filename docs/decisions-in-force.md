# Decisions in force

One line for each decision that still stands, by subject. Why it was decided, and what else was tried, is in
[DECISIONS.md](../DECISIONS.md) under the same number. *In part* means that a later decision replaced some of it, and that the
line says what is left. What was replaced as a whole is not here.

## Records and signatures

- **D6** *(in part)*: The first fields of a record are always present, null when empty; only fields added later are left out when empty.
- **D7** *(in part)*: A record is accepted only if it re-encodes to exactly the same bytes, and an unknown field in the clear refuses it.
- **D8** *(in part)*: A signature covers a string that names the kind of record, so a signature on one kind never counts for another.
- **D12** *(in part)*: A version's sealed metadata holds a title, a media type and a language hint.
- **D16** *(in part)*: An unpin command names the pin and the CID of a version record; without a version it means the whole pin.
- **D29**: A signed command is accepted within five minutes either side of the server's clock.
- **D70**: A signed command names the origin of the instance it is for, and any other instance refuses it.
- **D143** *(in part)*: Nothing of protocol 1 is read: strings and schema numbers differ, and its records, index and store are refused by name.
- **D374**: Additions to a record go into ext, and crit names what a reader must understand; any other unknown clear field refuses it.
- **D376** *(in part)*: A record of schema 4 has its signature in a list, which holds one Ed25519 entry.
- **D380**: A version can name its sources as pin and version, never as a link; what is checked is that such a signed record exists.
- **D387**: An older kunai refuses records of schema 4 by their number, so instances are updated first and clients after.
- **D388**: Each kind of record has one size limit for writing and reading; a head record may have 1 MiB.
- **D389**: A record of schema 4 must have exactly one Ed25519 signature; every reader refuses any other list.
- **D396**: v1 is the name of a fixed set of numbers in SPEC.md, and docs/v1-freeze.md lists what must be true before the freeze.

## Sealing and keys

- **D9** *(in part)*: A version's metadata is sealed with a purpose tag, the pin's key and the version's number as associated data.
- **D75** *(in part)*: A file or tree block is sealed with a nonce derived from its key and text, so what did not change keeps its block.
- **D144**: Each folder and file has a key derived from its folder's key and its name, so a key opens what is below it and nothing else.
- **D145**: Each link in a tree has an 8-byte tag from the child's key, so the holder of one path's key can check that it belongs to the pin.
- **D146**: A single-file pin is sealed exactly as a file in a repository is, without the version's number.
- **D172**: A re-key uploads the resealed blocks, then ends the links at or below the path, and publishes last.
- **D173** *(in part)*: The owner's sealed note remembers the epochs of re-keyed paths, so one deleted and made again never goes back to an old key.
- **D244**: A reader computes a block's nonce again and refuses another, so that one block cannot open to two texts.
- **D272**: Re-keyed paths count for the whole pin, so an old key opens no new version on any branch.
- **D273**: A submodule's commit ID is a sealed block, since git IDs never appear in the clear.
- **D310** *(in part)*: Blocks are compressed with zstd level 9 and a dictionary of kunai's own before sealing; the seal's label says so.
- **D311**: Plans count stored, compressed bytes; the server is never told how large a file is uncompressed.
- **D312**: Tree blocks are compressed too, and a folder is split by the size of its entries before compression.
- **D313**: Whether a pin is compressed is in the owner's sealed note, so every client of the owner knows and nobody else.
- **D314**: A large file is cut where its content says, seen through a key of its own, into pieces of 512 KiB to 1 MiB.
- **D334**: Decompression reuses its context; compression begins anew for every block, so that the bytes never depend on the order.
- **D335**: A text of 256 KiB or more is tried at zstd level 1 first and left uncompressed if that does not make it smaller.
- **D337**: A reader tells from a block's size whether it is compressed and opens it only once.
- **D375**: What a random nonce seals in a record of schema 4 also commits to its key, so it cannot open under two keys.

## Versions, branches and repositories

- **D13** *(in part)*: A single-file pin's text is UTF-8 without NUL, at most 1 MiB less 40 bytes; version records and grants are at most 64 KiB.
- **D66**: The CLI and the browser remember the highest signed head sequence they saw of each pin and refuse a lower one.
- **D71**: A rolled-back pin is accepted only on purpose: with --accept-rollback, or by saying yes in the browser. Own writes are remembered too.
- **D72** *(in part)*: A version holds either one text or one root tree and is also a git commit, whose ID is sealed in its metadata.
- **D74** *(in part)*: A tree block lists a folder's entries in byte order of their names; names are NFC, unique ignoring case, and never .git.
- **D76** *(in part)*: A folder too large for one block is split where its names say; chunk lists of older files have one fixed shape and are still read.
- **D77**: A reader checks one path with only the blocks on it, and a change rewrites only the folders above what changed.
- **D103**: A pushed commit's author, committer, headers and message are kept as raw bytes, so its ID survives; its subject is the version's title.
- **D116** *(in part)*: Several versions go in one request with one head and one IPNS record, and are published together or not at all.
- **D215**: A reader that finds a head record gone asks for the IPNS record again and goes on if it names another head.
- **D237**: A tree may be 512 folders deep and a large folder's parts nest 16 levels, so that hostile data cannot exhaust the stack.
- **D267**: All branch and tag names are sealed in the head record itself, which is at most 1 MiB; signed tags keep their IDs.
- **D268**: Each branch or tag has a keyed handle in the clear, so a link's reader finds what it follows without learning other names.
- **D269**: A head record names the one it replaces, so that two writers take turns and none overwrites the other unseen.
- **D270**: Version numbers are in the signed records; a push that comes second renumbers and signs again and sends no block twice.
- **D271**: Versions that no name reaches are kept through a list in the signed head, which also lets a cut push go on.
- **D276**: A version made after a re-key holds its parents' commit IDs, so that git clone through a newer link works and is shallow there.
- **D277**: A branch is published once more under the current keys before it becomes the default or a link follows it.
- **D278**: A new pin's default branch is main, else master, else what HEAD names, else the first branch pushed.
- **D280**: An owner finds a version number on every branch; a share link finds it only in the history of what it follows.
- **D281**: History and diff compare a version with its parents and not with the number before it.
- **D283**: The old git modes 040000 and 100664 are kept as written, so that old histories can be imported with the same IDs.
- **D290**: A version that kunai makes itself after a re-key says so in its author and message.
- **D383**: A fork is a new pin with new keys that names its origin in every version; git history keeps its commit IDs.
- **D384**: A plan's limit for forks is checked by the client, because the instance is not told that an upload is a fork.
- **D394**: A refused fork says that publishing a copy is no way round it; the link is checked before a key is made.

## Share links and grants

- **D88**: Below a link, /files/<path> is a page or bytes, /raw/<path> bytes, /ls a JSON listing and /bundle a tar.
- **D147**: The path a link covers is sealed for the owner; its reader learns only the last name, and sealed parts are padded to 512 bytes.
- **D148**: A revoked link's lookup ID is kept until its creating request is too old to repeat, and deleted rows are overwritten.
- **D149**: The owner's client keeps no tokens: a lost link cannot be shown again, and the owner makes another.
- **D152**: There are no public pins, short aliases, links with a key or wrapped keys in the head; git push warns of a secret and goes on.
- **D156**: A link that follows a pin shows the newest version that remains; a link to one version ends with it.
- **D157** *(in part)*: Unknown, expired and revoked links get one answer, one status and one count against the budget for misses.
- **D163**: A share link is shown once; lists name it by its label or the start of its ID.
- **D171**: A pin's links are listed in the order they were made, the newest first.
- **D274**: A share link shows the one branch, tag or version it follows and does not list the others.
- **D348**: A link too short to be whole gets a notice that part of it is missing, told from the address alone, still with 404.
- **D381**: A grant says in the clear, by its handle, which branch or tag it follows, so the server has nothing to remember.
- **D382**: Whether a reader may fork is a permission in the link, off by default, and is called no barrier.

## Accounts, agents and seeds

- **D23** *(in part)*: When two devices take the same pin number, the server refuses the second and that client moves on to the next number.
- **D31** *(in part)*: The server stores the seed sealed under a passkey's PRF output; whoever has that output proves it with a signature, without a session.
- **D32** *(in part)*: When its pins have to be found by scanning, a client asks for each number and stops after 20 in a row that were never used.
- **D49**: A seed as text is kunai-seed-v1: and its base64url, in key files, exports and KUNAI_SEED; the bare form is still read.
- **D83**: Limits are set in plans in a TOML file; without one there are free and pro, and a limit left out of a plan does not exist.
- **D84**: A publish over a plan's limit is refused by name; nothing is ever deleted for a plan, and reads and unpins do not look at it.
- **D85** *(in part)*: A pin belongs to an account by a claim that both keys sign; the operator assigns plans, and all else has the default plan.
- **D97**: A pin changes plans by claim or unclaim only if all that it holds fits the new plan.
- **D174**: A seed's list of pins is itself an ordinary pin at a reserved number, counted down from 4294967295.
- **D175**: A passkey's keychain holds the seed alone; only the account pin says how many pins there are.
- **D176**: The account pin has one file for 64 pins, whose sealed name says when it last changed and how many pins in it are live.
- **D177**: After 4,000 versions the account pin starts over as a new pin at the next reserved number, and the old one is unpinned.
- **D178** *(in part)*: The clients, not the instance, leave the account pin out of the plan's figure and keep it under 16 MiB.
- **D181**: A favorite is stored with a copy of its row, so favorites show after one read; there are at most 500.
- **D182**: The CLI notes only which pins changed and describes each from its newest signed record when it writes the account pin.
- **D183**: The CLI does not wait out a rate limit for the account pin: it says that the list is behind and tries at the next command.
- **D186**: The scan for a seed's pins runs only when the seed may have pins: it came from elsewhere, or its account pin is gone.
- **D187**: A new pin's number comes from the account pin when the first one tried is taken; numbers are never skipped.
- **D242**: Each signed claim works once, so that an old one cannot undo an unclaim.
- **D299**: The recovery phrase is the seed itself as 24 BIP 39 words, shown once, with three words asked back.
- **D300**: An account can have several passkeys, which the instance lists and can remove; adding one needs its own and the account's signature.
- **D301**: The app counts the ways back to a key (passkeys, key file, phrase) as far as this browser knows, and warns at one or none.
- **D361**: Several first runs at once make one key between them; the CLI says where the file is and never prints the seed.
- **D386**: An agent's seed is derived from its owner's by a name; the name is kept in the owner's account pin and never removed.
- **D391**: An agent's seed is marked as one in its text, and its new pins are linked to its account unasked, so that they are kept.

## Server: requests, limits and caching

- **D20** *(in part)*: Blocks may be cached by anyone as immutable, a pin's version list and IPNS record for 5 seconds, and errors not at all.
- **D24** *(in part)*: 201 for a new pin, 200 for a version or a repeat, 409 with the current head for a conflict, 410 removed, 451 denied, 429 slow down.
- **D51** *(in part)*: A write pays its rate limit before it is parsed, and an error text of Kubo goes to the log and never to the client.
- **D52** *(in part)*: Rate limits count an IPv6 client by its /64 network, and an IPv4-mapped address as IPv4.
- **D54**: A request's headers must arrive in 15 s and an ordinary request end in 60 s; 1,024 connections may be open. All are settings.
- **D57** *(in part)*: A publish purges the pin's cached list and IPNS record from the CDN, and a removal or deny purges what was removed.
- **D62** *(in part)*: IDs and numbers in a cacheable address must have their one canonical spelling; any other gets 400 with the right one.
- **D64** *(in part)*: Writes are also limited in bytes, per address and per pin; on a disk 90% full new pins get 507 and existing ones go on.
- **D67** *(in part)*: A pin's version list is paged: the newest 100 at first, up to 1,000 on request, with the address of the next page.
- **D79**: A folder is uploaded in steps: ask which blocks the pin has, stage the others, publish the root. Staged blocks last a day.
- **D82** *(in part)*: A publish checks only blocks that the pin did not hold yet, by shape and size, and remembers what each one adds up to.
- **D92**: A bundle is a tar stream that kunai writes itself, checked block by block; a failure ends the stream with an error.
- **D109** *(in part)*: Every 429 says how long to wait, and the CLI and git helper wait that long, up to 900 s for a request.
- **D111**: Many blocks travel as a CARv1 stream, read and written by kunai's own code, which checks each block as it arrives.
- **D112** *(in part)*: One version can be fetched as one stream, less what another version of the same pin holds.
- **D113** *(in part)*: Streams are counted: 64 at once, a quarter of them for one address, 503 beyond that; one that stands still is ended.
- **D115**: Many blocks are staged in one stream whose signed command, sent first, covers their list; groups that arrived whole are kept.
- **D118** *(in part)*: The check of a published tree reads the next blocks ahead, but checks them one by one in order.
- **D121**: The server sets TCP_NODELAY on every connection, so that short streams do not wait.
- **D154**: The access log has route patterns and never a path, and libraries log at info at most.
- **D158**: Upload streams are not compressed, since blocks are ciphertext; a Content-Encoding is refused.
- **D184**: One address may make 60 writes a minute by default.
- **D210**: Clients read signed records, lists and grants from the server and encrypted blocks from the block address.
- **D212**: A block that does not match its hash ends the read with an error that names it; no other source is asked.
- **D213**: A link reads out at most KUNAI_LINK_MAX_BYTES (1 GiB) of a file or folder; above that 413 names the kunai get command.
- **D220** *(in part)*: The server takes a chunk list only in the one shape that its size allows.
- **D222**: An upload may announce its totals in an unsigned header, which can only get it refused early; the bytes are checked anyway.
- **D223**: Staged bytes count together with what the pin and its account already store.
- **D224**: All upload streams share 192 MiB of memory, and none waits while it holds memory that another needs.
- **D230**: CDN purges are rows in the index, written with the change and deleted only when the receiver has confirmed.
- **D238**: A client address in a header is believed only from the proxies in KUNAI_TRUSTED_PROXIES, and none is trusted by default.
- **D239**: What a request may cost is decided before its body is read: rate limit first, then a share of a fixed memory budget.
- **D240**: The server speaks HTTP/1.1 only, gives one address a quarter of the connections, and ends streams that stand still.
- **D243**: The server does not compile with unwrap, panic or indexing in it, but for a few exceptions with a reason.
- **D284**: One request streams up to 256 versions of a history and sends each block once.
- **D288**: How full a disk is counts as df does: used, out of used and available.
- **D298**: Responses carry strict headers: HSTS on https, few browser features, a resource policy; a request's headers may take 16 KiB.
- **D322**: One request answers with up to 256 blocks, 4 MiB at most; clients use it only while the server itself is the block address.
- **D326**: The app's own files are sent with gzip; pages, records and API answers never are, because sizes can tell secrets.
- **D339**: The server gives freed memory back to the system, with the same glibc setting as the CLI.
- **D354** *(in part)*: An answer's ETag names the version, its form and the handle of the branch or tag followed, so a 304 opens nothing.
- **D355** *(in part)*: A held request keeps IDs, a handle and the request itself, token included, and no key that it opened.
- **D356**: A publish, removal or revoke wakes only those who wait for that pin, and at most 16 are answered at one time.
- **D357**: Held requests are capped, 64 for a link and 64 for an address, and last 50 seconds at most; over a cap is 429.
- **D358**: An error is a line "code: sentence", or JSON when asked for; what cannot change says so instead of letting a client wait.

## Server: index, blocks and storage

- **D18** *(in part)*: The index is SQLite through rusqlite with SQLite built in, not sqlx.
- **D21** *(in part)*: Only a pin's current head record is hosted; the one that a publish replaces is deleted.
- **D59** *(in part)*: A block is shared and not owned: it is deleted only when no version of any pin uses it any more.
- **D65** *(in part)*: A write locks its own pin and blocks and not the whole instance, so different pins are written side by side.
- **D78** *(in part)*: The index has one row for each block and pin with a count of what keeps it, so a publish writes rows only for what changed.
- **D80** *(in part)*: The blocks of a removal are released through a queue in the index in bounded steps, so the work survives a restart.
- **D119** *(in part)*: A replaced head record is no longer served as soon as the publish answers, and is deleted in the background.
- **D126**: The bytes a pin has staged are kept as a total by triggers in the index and not added up for each request.
- **D200** *(in part)*: A block is stored as ipfs/<cid> and an IPNS record as ipns/<pin>, the paths of an IPFS gateway, so a CDN can serve the store.
- **D205**: A freed block stays in the queue until the store has really deleted it.
- **D252**: A write that has begun is finished even if the client goes; the store is written, then the index, and fsck finds leftovers.
- **D257**: One database connection writes and 4 to 16 read, so that readers do not wait for a write.
- **D289**: A missing block is a 404 only if the store itself is there; else the answer is 503, and nothing starts a second store.
- **D302**: Every request to a remote store ends within a set time; after three failures it is left alone until it is found well.
- **D304**: docs/durability.md lists when each write reaches the disk, and a test reads that order from the system calls.
- **D306**: Every hour the server checks a part of the blocks in the store, going round the index, and reports what is missing.
- **D315**: Small blocks that arrive together share one object, a pack; the index says where each is, and only a rewrite frees the bytes.
- **D316**: With a block address other than the server, small blocks are not packed unless the operator says so; clients ask the server for those.
- **D317**: fsck --repair takes in packs that the index does not know and forgets lost ones; a damaged pack is only reported.
- **D319** *(in part)*: A write answers only once the index's log is flushed, those who wait share a flush, and a failed flush ends the server.
- **D320** *(in part)*: Small files of the local store that wait at one time are written and flushed as a group.
- **D321**: Removals that come together share one emptying of the database's log before they answer.
- **D328**: Several threads flush a group of files, and a publish's blocks and its IPNS record are one ordered job.
- **D329** *(in part)*: Publishes and removals that wait together are one transaction; one that fails takes back only its own part.
- **D330**: Emptying the log asks the server's own readers to stay out for a moment, at most 100 ms, and one thread deletes freed files.
- **D338**: Checking and streaming a history reads packs whole and many versions ahead, for a store that is far away.
- **D340**: The database's log is copied and starts over at 6 MiB, whoever writes.

## IPFS and IPNS

- **D3**: kunai-core has its own small encoder and verifier for IPNS records instead of the rust-ipns crate.
- **D14**: IPNS records are signed for 100 years with a TTL of 5 minutes, so nobody has to sign them again; kunai republishes them.
- **D15**: IPNS records carry V1 and V2 signatures; kunai checks V2 and that the V1 fields match the signed data.
- **D17**: The server verifies every IPNS record itself before it gives it to Kubo, since an offline Kubo stores bad ones too.
- **D25** *(in part)*: A failed IPNS put never fails a publish.
- **D30**: Tests and the Compose stack run Kubo 0.41.0; the tests run it offline.
- **D61** *(in part)*: What kunai puts into Kubo is pinned block by block, not recursively.
- **D63** *(in part)*: IPNS records are put again every 12 hours, the stalest first, 32 at a time with a limit for each, and a slow cycle is warned of.
- **D81** *(in part)*: Kubo announces all that is pinned in it and nothing else (Provide.Strategy pinned).
- **D122** *(in part)*: No request waits for Kubo: what it has to be told is a queue in the index, written with the change and retried until done.
- **D201** *(in part)*: Kubo only announces where blocks are and speaks no Bitswap, since a connected client would then never try the HTTPS address.
- **D203**: /ipns/<pin> may be cached for the 5 minutes that the record itself says; clients ask the API for the newest one.
- **D207**: Kubo holds only records and root trees and no content; it is no second copy, so only a backup restores a lost store.
- **D208**: The empty block bafkqaaa is an object in every store, because IPFS nodes ask an address for it first.
- **D209**: kunai's node announces an HTTPS address that it does not serve itself, with Kubo's stock settings and no patch.
- **D275**: Only the head record and the versions that names point at are announced to IPFS, each with its root tree.

## Removal, takedown and abuse

- **D22** *(in part)*: Unpinning a version removes its content and keeps its signed record; an unpinned pin is gone and cannot be published to again.
- **D26** *(in part)*: The operator blocks a pin or CID with deny, undoes it with allow and lists with denylist; what is denied answers 451.
- **D55** *(in part)*: The denylist is checked by publishing, making links, every read, the republisher and resync-kubo.
- **D86**: Denying a version denies its record, its root and every block of its tree that no other live version uses.
- **D204**: deny always deletes the blocks that no other pin uses, and exits with 1 if the store failed to; allow does not bring them back.
- **D225**: An unpin deletes the blocks for up to 20 seconds before it answers; the rest goes in the background.
- **D247**: Pins without an account have limits by address and end after 90 days unopened; the account pin claims itself.
- **D248**: Every removal is a row in a log that refuses changes; what the instance removed answers 410 and says so.
- **D249**: A report keeps the share link until it is closed, then erases it; no address of the reporter is kept.
- **D250**: Blocking a key stops new versions, links and claims and removes nothing; the owner can still unpin and turn off links.
- **D258**: An unpin waits for its own pin's blocks only, and those who wait at one time share one pass of deletion.
- **D307**: An operator may ask for proof of work, SHA-256 bound to the pin for an hour, before pins without an account. It is off by default.

## Backup, restore and migration

- **D27** *(in part)*: reindex rebuilds the index from the signed records in the store, and resync-kubo gives Kubo back what it should hold.
- **D58** *(in part)*: A backup holds a snapshot of the index and each block it names once; restore checks every hash and IPNS signature first.
- **D60**: Removing a version leaves a small marker in the store, so that a rebuilt index does not bring the version back.
- **D87**: reindex walks the trees of live versions to rebuild the counts; claims and account plans come back only from a backup.
- **D155**: restore drops all share links, since a backup may be older than a revoke; --keep-grants keeps them.
- **D160**: restore opens and checks a backup before it replaces anything.
- **D232**: The index is migrated one version at a time, each in one transaction; a new index goes through the same steps.
- **D251**: The block store has a version of its layout, and one process migrates it in steps that can be repeated.
- **D253**: A backup writes blocks first and the index last, and keeps 7 older snapshots; restore prefers newer records in a store that survived.
- **D254**: fsck --repair mends only what follows from something else, with the server stopped; lost blocks are reported, not guessed.
- **D303** *(in part)*: Litestream can copy the index to a bucket as it changes; a restore from that copy keeps the share links.

## Command line and git helper

- **D93**: Folders are read by the rules of .gitignore files, not the machine's own excludes; names become NFC, .git and empty folders are skipped.
- **D94**: An update compares git IDs and reads, seals and sends only what changed.
- **D95** *(in part)*: kunai get -o writes beside its target and renames only when all is checked; it refuses a path that exists.
- **D99** *(in part)*: The git helper speaks fetch, push and option, since import and export would lose raw bytes of commits.
- **D100** *(in part)*: kunai://<host>/<pin> means https, or http on loopback; kunai::<url> names any address; KUNAI_GATEWAY reads from an IPFS gateway.
- **D101** *(in part)*: In git a version whose content was removed ends the history: its children become shallow commits.
- **D102** *(in part)*: The git helper puts nothing into a repository that it has not checked, and needs git 2.36 or later.
- **D104** *(in part)*: A push that fits in one piece is checked and built whole before anything is published, and can be run again after a break.
- **D105** *(in part)*: A push to a single-file pin must keep exactly its one file; title, media type and language stay as they were.
- **D114**: A stream's blocks go to an unnamed file, not memory; only blocks that an earlier one links to are taken, and the rest is asked for singly.
- **D120**: The git helper asks git many questions at a time and checks and compresses objects on all cores.
- **D128** *(in part)*: kunai and git-remote-kunai are two programs of one package, so one install gives both.
- **D159**: The CLI and the browser leave the same things out of a folder and say so; --include-all takes them, but never .git.
- **D170**: A push or update reads each block of the old version once and keeps it until the end.
- **D185**: kunai update without --title keeps the pin's title, for a folder as for a text.
- **D211** *(in part)*: Files are read ahead within a fixed window, which bounds the memory of get, verify and clone whatever the file's size.
- **D216**: A large file is read and sealed twice and not kept: once for its hashes, once to send; a change in between stops the upload.
- **D217**: A push copies git blobs over 256 KiB to one unnamed file in the repository's folder and sends them from there.
- **D218**: A re-key reads the pieces of a large file twice instead of keeping a copy on the disk.
- **D219**: A file that is over one block or not text is published as a folder with that one file.
- **D229**: Every wait for a rate limit is announced with its reason, its length and when the client gives up.
- **D245**: Names, titles and messages from a pin are escaped before a terminal shows them; --json and files are exact.
- **D259** *(in part)*: The git helper reads versions ahead from the server's unproven list and still checks each against the signed history.
- **D264**: kunai ends quietly when the program that reads its output has gone.
- **D279**: kunai new prints the address of the next pin and reserves nothing.
- **D282**: A share link refuses --branch and --tag and says that it shows what it was made for.
- **D286**: A push reads up to 64 nearby commits itself to tell what is new or a fast-forward, and asks git otherwise.
- **D287**: The CLI sets glibc's threshold so that freed large blocks go back to the system, and memory stays flat for large files.
- **D297**: The CLI's directory and files are readable by their owner alone from the first byte, and are put right at each start.
- **D323**: The CLI and git helper ask for up to 128 small blocks at once, and for each on its own where that brings little.
- **D327**: kunai pins --rebuild reads each pin with the number it already has instead of searching for it.
- **D332**: git gets the files of a large fetch in packs of 24 MB or more while it runs; commits, folders and tags go in last.
- **D333**: A push reads, seals and scans the files of up to 64 commits ahead on all cores, and makes the same blocks as one by one.
- **D336**: The first pass over a large file runs its steps side by side on several threads, with short queues that bound memory.
- **D359**: kunai wait checks each new version itself, needs a share link, and ends with 3 when its time runs out.
- **D362**: A link can come from standard input or KUNAI_LINK instead of an argument, and programs that kunai starts do not inherit it.
- **D393**: A link given as an argument works, and the CLI says once how to do without; the examples show standard input first.

## Browser app

- **D33** *(in part)*: The browser keeps the seed in IndexedDB, asks for persistent storage, and can export it as a key file that the CLI reads.
- **D34**: kunai-core runs in the browser as WebAssembly; the built files are committed, so building the server needs no wasm tools.
- **D35**: The app is plain ES modules without a bundler; records, CIDs, sealing and checks are done in WebAssembly.
- **D39** *(in part)*: The Markdown renderer is a WebAssembly module of its own that is loaded only when needed; the modules are built for size.
- **D41** *(in part)*: A new text's language is guessed while one types or pastes, until it is given a name.
- **D42**: Scripts and styles are served under a path with the hash of the whole build and are immutable, so files of two builds do not mix.
- **D43** *(in part)*: The browser checks signatures, links and hashes itself from raw blocks, and the version shown must be the one that verifies.
- **D44** *(in part)*: Looking at pins never makes a key; the browser makes one at the first publish.
- **D45** *(in part)*: The page of an own pin offers a new version of a text, and removing one version or the whole pin.
- **D96** *(in part)*: The browser checks a path in a repository with the CLI's own code, and a listing has to name exactly the verified entries.
- **D130**: The app has a plain text area as editor, a small lexer of kunai's own for code, and three WebAssembly modules loaded on need.
- **D132** *(in part)*: A browser gets an error as a page, other programs as text, with the same status.
- **D133**: New pin is Alt+N and search Ctrl+K or Cmd+K, because browsers keep Cmd+N for themselves; the theme can follow the system again.
- **D135**: Text over 1 MiB stays out of the editor and is offered as a file; over the plan's limit it is refused.
- **D136** *(in part)*: A browser does not tell a page about symlinks, so a folder that has some needs the CLI; .git can never be pinned.
- **D137**: A folder is sealed in a worker a few MiB at a time, so memory does not grow with it; a cancelled upload starts over.
- **D139** *(in part)*: "+a -b" beside versions and "vN" beside files are worked out in the browser, over at most 20 versions.
- **D141**: All text has a contrast of at least 4.5 to 1, for which two greys of the design were moved.
- **D151**: The app opens the owner's pins from ciphertext with the seed, with no link; ciphertext and records answer to anyone with the ID.
- **D161**: A pin's own address is one fixed page that says nothing, whether or not the pin exists; a path in the pin stays behind the #.
- **D162**: No link exists until the button is pressed; it is made and copied at the press and shown once the server has the grant.
- **D164**: A link made on the page of an old version shows that version only; elsewhere a link follows the latest.
- **D179**: The browser re-keys a folder piece by piece, never holding it whole, and makes the same blocks as the CLI.
- **D188**: The WebAssembly files are shipped without function names, which makes them a third smaller.
- **D189**: A saved link is marked as ended only when it is opened and found turned off; the instance is never asked about the list.
- **D190**: The whole list of pins is read when the search field gets the focus, so that no request follows what is typed.
- **D191**: The star in a pin's header is a favorite for its owner; in the same place a reader saves the link.
- **D193** *(in part)*: Search opens a box over the page, Pins is a page of its own, and the details are behind one Details button.
- **D194**: All pages have one content width of 796 px.
- **D214**: Every page of the app names the block address itself, and its content policy allows exactly that one.
- **D260**: A page loads the WebAssembly module only when something first needs it.
- **D285**: The branch and path in the address of an own pin stay behind the #, so the server never sees a name.
- **D293**: Every script and module is loaded with its hash, the folder worker included, and the policy lets nothing else run.
- **D295**: The app runs under Trusted Types with one policy, for the renderer's HTML and the folder worker's address only.
- **D296**: The seed in a browser is sealed under a key that WebCrypto does not export; on a plain http address it stays raw.
- **D324**: Only the CLI has a switch for compression; the app keeps to it and says nothing.
- **D325**: A page lists the modules it will need, with their hashes, so that the browser loads them at once.
- **D341**: Corners are square, surfaces have the page's own colour with 1px lines, and nothing has a shadow.
- **D342**: The owner can edit one text file of a folder pin in the browser: one signed git commit, refused if the branch has moved.
- **D343**: Share opens a panel under its button, or a sheet on a phone, with the links and the form for a new one.
- **D344**: A new pin's page asks for one thing: to keep the key by passkey, phrase or file, which also puts the pin into the account.
- **D345**: The account page has the profile, the ways back and the plan; removing a passkey asks in its row.
- **D346**: Clone is a button that opens the lines for git and the CLI; without scripts the lines are simply there.
- **D347**: Another person's pin says "Shared with you" and a short key; an official pin shows its author and badge.
- **D349**: docs/design has the design's artboards and docs/screens a picture of each built screen; a test checks that none is missing.
- **D350**: The owner can delete a file of a folder pin in the browser, as one commit after one question; an emptied folder goes too.
- **D351**: Share and Details are icons, and the signature check is in the details unless it fails: then its panel opens by itself.
- **D352**: The details show a pin's IPNS name and a version's CID as bare addresses, and tell the owner until when the pin is kept.
- **D353**: The sidebar lists the five pins that changed last; favorites, saved links and all pins are at /pins.
- **D385**: The browser forks texts and folders up to 64 MiB; for more, or a repository, it shows the command.
- **D402**: `localStorage` says whether this browser holds a key and how many rows its lists had, so that a page starts in its owner's shape; never whose key.
- **D403**: An outline takes its place in the first frame and is drawn only after 150 ms.
- **D404**: The WebAssembly is compiled while it downloads, and run only if its hash is the one that the page names.
- **D405**: An own pin can be read before its share links, proofs and README are there.
- **D406**: What fades in starts at half opacity, so that it can be read from its first frame.
- **D407**: Panels slide by a transform; width and height are never animated.
- **D408**: A pin's name is never stored for the next page; the browser's own picture of the old page bridges the change.
- **D409**: The style sheet stands before the script in the head, or browsers drop some view transitions.
- **D410**: A font that is not there in time is not swapped in later.
- **D411**: A list that is refreshed keeps the rows that say the same.
- **D412**: The mark for an action that takes a while is a turning square.

## Rendering and secret scanning

- **D4**: The secret scan uses regex-lite, not regex, to keep the browser's module small.
- **D38** *(in part)*: Markdown goes through pulldown-cmark and ammonia; images become links, a pin cannot use the page's classes, big code is not coloured.
- **D46**: When the language of a text is guessed, a code fence at the start of a line means Markdown.
- **D47** *(in part)*: The scan knows common credentials, wants key material under a private key header, skips placeholders and never shows the secret.
- **D90** *(in part)*: A repository file is text when it is one block of UTF-8 without NUL; HTML is shown as source; one range gives at most 16 MiB.
- **D117**: The scan first looks for fixed strings in one pass and tries a pattern only on lines that hold one of its strings.
- **D127** *(in part)*: git push scans every new or changed text file of every pushed commit and names file, line and rule, never the secret.
- **D134**: The app warns of secrets while one types and before a folder is uploaded; "Pin anyway" goes on.
- **D150**: What the scan found travels in a note in the version that only the owner can open, for a warning when a link is made.
- **D165**: The warning at a link counts findings in older versions the link reaches; for one path only those under it.
- **D169**: The secret scan reports a share link in a text, since whoever reads it could open the pin behind it.

## Agents and MCP

- **D360**: kunai mcp runs the kunai command for each tool, offers no risky options, and marks text from a link as somebody else's data.
- **D363**: When an MCP client goes away its call is stopped and not answered; what was already published stays.
- **D390**: kunai mcp ends only after the programs it started, and on Linux a signal that ends it ends them too.
- **D392**: The commands and guides tell an agent to put a new link into the message that ends its turn, where its reader sees it.
- **D398**: The rule that a changed copy is a fork stands in the first words of kunai mcp, since a model may never read a tool's description.

## Timestamps and proofs

- **D364**: Proofs are OpenTimestamps files, read by a small parser of kunai's own that refuses steps it does not know.
- **D366**: One list of calendars says whom to ask and which names a proof may hold; no address from a proof is ever followed.
- **D367**: A block's header must come alike from at least two sources, and the kunai instance does not count as one.
- **D368** *(in part)*: An instance calls a proof complete only after it checked it itself, and readers check it again; a removed version's proof goes too.
- **D369**: A version is stamped by kunai stamp, by sharing it or by the owner's button, never by publishing; pending is not a failure.
- **D370**: kunai compare says which of two versions was in an earlier block, or that they tie, and whether their contents match.
- **D372**: A calendar gets a hash of the version's digest and 16 random bytes, so it cannot tell what was stamped.
- **D373**: Only the owner and holders of a link to a version learn whether it has a proof; anybody else gets one fixed 404.
- **D377**: The owner's client seals finished proofs into the pin as blocks of its own when it next signs a head.
- **D378**: Any link gives the proof of the version it shows, also a link to a single file.
- **D379**: On request a version names a recent Bitcoin block, two below the lower tip of two sources, so it was not made before it.
- **D400**: The first timestamp of a kunai version seen to complete, in Bitcoin block 982043, is kept as a test that needs no network.

## Operations and releases

- **D2**: The Rust crates are pinned to the major versions that were current in December 2026; the core's also build for the browser.
- **D56**: In the Compose stack kunai shares Kubo's network namespace, Kubo's RPC and gateway stay on 127.0.0.1, and kunai does not run as root.
- **D129** *(in part)*: An outage of Kubo or a disk over its mark makes an instance degraded, not down: it still serves and takes writes.
- **D140** *(in part)*: Official pins and their badge come from a file of the operator's, KUNAI_OFFICIAL; the key that signs them is never on the server.
- **D167**: The guides at /welcome, /cli and /about lead to the operator's official pins while their links work, else to built-in texts.
- **D231**: Health in detail is at an operator address of its own, without a password; the public one says only up and accepting pins.
- **D233**: The committed WebAssembly is the same bytes wherever it is built with the pinned tools; no local paths are in it.
- **D235**: A security advisory or an unmaintained crate fails the build; an exception needs a reason and a date.
- **D241**: The operator's address refuses host names with a dot, so web pages cannot reach it; a panic is logged as a place, without its text.
- **D255**: In Compose, kunai is restarted after Kubo, because it lives in Kubo's network namespace.
- **D261**: Metrics are at the operator's address with route patterns as labels; the log is text or JSON and never has a client's address.
- **D262**: kunai-server check names every wrong setting at once, and serve refuses the same ones but does not wait for the store or Kubo.
- **D263** *(in part)*: Releases are static programs for Linux and builds for macOS, put in place by an install script that needs no root.
- **D292**: A release signs a list of the app's files and hashes, and kunai check-app holds an instance to it.
- **D294**: Releases are signed with ssh-keygen on the owner's machine, never by CI, and the installer refuses anything unsigned.
- **D305**: An optional canary in the server publishes, shares, reads and removes a pin of a new key each run, outside all limits.
- **D308**: The alert for a replica that is behind compares changes with uploads, because Litestream does not count its errors.
- **D318**: The browser runs the same C zstd as the CLI, so building its module needs clang 18.
- **D397**: kunai is under the MIT licence; the notices of the libraries in it are still to be gathered before the first release.

## Tests, measurements and tools

- **D5**: A test tool, kunai-exit-test, writes a pin straight to Kubo and reads it back through gateways with no kunai server.
- **D36**: scripts/verify.sh runs the checks of each gate, and work counts as done only when its gate passes.
- **D37**: A tool measures how fast and reliably IPNS resolves from outside; it is tested against a fake gateway with known faults.
- **D110**: scripts/bench.sh drives the real programs on flask, go and rust at fixed commits and compares them with git over HTTP.
- **D142**: Browser tests each have a server of their own and run three at a time, with a higher write limit for the one address.
- **D168**: Every request of every browser test is searched for every share token seen in that test, uploads included.
- **D192**: The test with 10,000 pins publishes real signed pins, and measures again after 200 old ones changed.
- **D202**: Tests take the limit for a full disk from KUNAI_DISK_HIGH_WATER_PCT, so that they run on a full machine too.
- **D206**: The IPFS gateway conformance tests run on a real server whose foreign blocks an example program puts in by hand.
- **D221**: The crates for hashing and sealing, and kunai-core, are optimised in debug builds too, or the tests take minutes.
- **D226**: With KUNAI_STATS on, /api/v1/stats also counts the bytes that the server sends and receives.
- **D227**: A test measures a command's peak memory from a small process of its own, since Linux passes on the parent's peak.
- **D228**: Release builds have no kill points for tests; the tests that need them are ignored there by name, with the reason.
- **D234**: CI runs the gates of scripts/verify.sh, one job for each, so that a failure can be repeated by hand with the same words.
- **D236**: Code is formatted at 160 columns, and every warning is an error but for two lints of taste.
- **D246**: Parsers are fuzzed with inputs that the target signs and seals itself, and an ordinary test replays the corpus.
- **D256**: Load is measured on the real server by a tool with up to 256 clients; indexes of millions of blocks are written directly.
- **D265**: Tests find a free port by connecting to it and not by listening on it.
- **D266** *(in part)*: Re-key's memory is tested by how little it grows from a file of 192 MiB to one of 576 MiB.
- **D291**: verify.sh all runs on a normal disk: it cleans up after each gate, and builds keep line tables only.
- **D309**: Distance is simulated by a proxy that delays, without loss or jitter, so its numbers are a lower bound.
- **D331**: The load test can sign its requests before the clock starts, so that it does not measure itself.
- **D371**: Trials with a real model are run by hand and a person judges them; they are in no gate.
- **D395**: A script takes one real timestamp through Bitcoin in two runs a day apart and checks it with the official client; no gate runs it.
- **D399**: The fuzz corpus keeps an input only if it reaches code that no other does, 4,681 files in all.
- **D401**: The clean-up kept the corpus at the same coverage, `permanent` as a JSON field and "protocol 1" in refusals of what it made.
- **D413**: How early a page is readable is compared with the code of before on the same machine, and a frame's difference is not counted.
- **D414**: A share link is painted as soon as it can be read; the place of what is still to come is kept, so nothing moves.
