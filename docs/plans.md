# Plans

A plan is a set of limits an instance applies to what a pin, or all the
pins linked to one account, may store and upload. Plans are instance
policy: each instance defines its own, and kunai.io's are listed below.
There is no payment code; an operator assigns plans by hand.

## The shipped plans

Without a plans file, an instance uses these two, and `free` is the
default for every pin and account.

| Limit | free | pro |
| --- | --- | --- |
| `file_size`: largest file | 25 MiB | 100 MiB |
| `files_per_version`: files in one version (symlinks count) | 10,000 | 50,000 |
| `bytes_per_version`: bytes in one version, as a snapshot | 100 MiB | 1 GiB |
| `live_bytes_per_pin`: bytes one pin stores, all versions, each block once | 250 MiB | 5 GiB |
| `live_bytes_per_account`: bytes stored by all pins linked to an account | 1 GiB | 50 GiB |
| `upload_burst`: bytes a pin may stage at once | 250 MiB | 5 GiB |
| `upload_per_hour`: bytes of upload budget regained per hour | 100 MiB | 2 GiB |
| `grants_per_pin`: share links one pin has at a time | 25 | 500 |
| `names_per_pin`: branches, tags and other refs of a pin | 1,000 | 5,000 |
| `fork_size`: content of a fork, each file once. The instance does not know which pins are forks: `kunai fork` keeps to this | no limit | no limit |
| `versions_per_pin`: versions a pin stores, also those no branch leads to until they are pruned | 10,000 | 200,000 |

Sizes are those of the blocks that are stored, so after compression: text
counts for less than its files are long. The server never learns how long
they are.

Every block counts once per pin however many versions use it, so a
repository with many versions of a few changed files costs little more
than one version.

## Who gets which plan

- An **account** is the profile key derived from your seed. Pins are not
  linked to it unless you link them: `kunai claim <link>`, or
  `kunai publish --account`. An agent's seed (`kunai key agent`) links its new pins to
  its own account unasked; `--account=false` does not. Linking is per pin and needs both the pin key
  and the account key; `kunai unclaim <link>` undoes it.
- A **linked pin** gets its account's plan. An **unlinked pin** gets the
  default plan.
- The operator assigns plans: `kunai-server plan set <account> <plan>`.
  An account nobody assigned is on the default plan.

`kunai account` (or "Your pins" in the browser) shows your plan, its
limits and what your linked pins store. `kunai-server plan usage <id>`
shows the same for any pin or account; `kunai-server plan list` lists the
plans and the accounts with an assigned plan.

## A tier for large files

[`deploy/plans.example.toml`](../deploy/plans.example.toml) writes out the two
plans above and adds a third, `large`, for files such as model weights: 64 GiB a
file, 256 GiB a version and a pin, 1 TiB an account. **These numbers are
placeholders** for the operator to set. To offer it:

1. Copy the file, change the numbers, and point `KUNAI_PLANS` at it.
2. Raise the upload budget per address, which applies to every plan:
   `KUNAI_RATE_IP_UPLOAD_BURST` (default 2 GiB) and
   `KUNAI_RATE_IP_UPLOAD_PER_HOUR` (default 1 GiB). Left as they are, one address
   needs days for a 64 GiB file.
3. Raise `KUNAI_STAGED_TTL_SECS` (default a day) if an upload may take longer
   than that. A 64 GiB file takes 15 hours at 10 Mbit/s.
4. Assign the plan: `kunai-server plan set <account> large`.

## What happens at a limit

- An upload is refused **before its bytes are taken** if what it says about itself
  is over a limit: the length of the request, and the `Kunai-Upload` header, in
  which the CLI, git and the app name the files, bytes and largest file of the
  version. `403 plan_limit`, as below.
- The limits are checked **again as the bytes arrive**, for every group of blocks:
  a pin never has more waiting for a publish than fits one version, and never more
  than fits beside what the pin and its account store. The header may be missing or
  untrue; then the publish finds the real sizes and refuses the version.

- A publish that would go over a limit is refused with `403 plan_limit`.
  The message names the limit, the plan, what is allowed and what the
  version or pin would reach; the JSON body carries the same in
  `current`: `{ "limit", "plan", "allowed", "value" }`.
- A staging request over the upload budget is refused with
  `429 upload_budget`, naming the plan and the budget left.
- The CLI checks the plan before it uploads, so a version that cannot fit
  is refused before any bytes are sent.
- A pin over a live-bytes limit, for example after a downgrade, is
  **read-only**: it takes no new versions until unpins bring it under the
  limit or it moves to a larger plan. Nothing is ever deleted because of a
  plan, and reading, unpinning and turning off share links always work.

## Defining plans (self-hosting)

Point `KUNAI_PLANS` (or `--plans`) at a TOML file:

```toml
default = "community"

[plans.community]
file_size = "50 MiB"
files_per_version = 20000
bytes_per_version = "500 MiB"
live_bytes_per_pin = "2 GiB"
upload_burst = "2 GiB"
upload_per_hour = "1 GiB"

[plans.unlimited]
```

- `default` names the plan for unlinked pins and unassigned accounts; it
  must be defined.
- Sizes are a number of bytes or a string with a unit: `B`, `KiB`, `MiB`,
  `GiB`, `TiB`.
- A limit left out does not apply, so `[plans.unlimited]` has no limits
  at all. Unknown keys are an error, so a typo does not silently remove a
  limit.
- Removing a plan from the file moves its accounts to the default plan.
- The file is read at startup; restart the server after editing it.

Other limits stay instance settings, not plan limits: the 1 MiB block
cap, request rates per address and pin key, the per-address upload
budget (`KUNAI_RATE_IP_UPLOAD_BURST`, `KUNAI_RATE_IP_UPLOAD_PER_HOUR`),
how long staged blocks wait for their publish (`KUNAI_STAGED_TTL_SECS`),
and the disk high-water mark that stops new pins.

## Pins without an account

Anyone can publish without an account, and a key costs nothing. What a stranger can
store is held by these limits, in the same file:

```toml
accounts = "optional"

[unclaimed]
pins_per_address_per_day = 100
bytes_per_address_per_day = "1 GiB"
total_bytes = "50 GiB"
unopened_days = 90
accounts_per_address_per_day = 20
```

| Limit | Default | At the limit |
| --- | --- | --- |
| `pins_per_address_per_day`: new pins from one address (a /64 for IPv6) | 100 | `429 unclaimed_limit` |
| `bytes_per_address_per_day`: bytes of blocks from one address | 1 GiB | `429 unclaimed_limit`, before they are read where the request says its size |
| `total_bytes`: what all pins without an account store together | 50 GiB | `507 unclaimed_full` |
| `unopened_days`: how long a pin stays that nobody ever opened through a share link | 90 | The instance removes it |
| `accounts_per_address_per_day`: accounts seen for the first time from one address | 20 | `429 new_accounts`. Without it, claiming each pin for a new key would pass by the others |

- Each is a number or `"unlimited"`. One left out has the default.
- The two limits per address fill up evenly over the day, and are kept in memory: a
  restart starts them again.
- **The lifetime** counts from the pin's last version, or from the day the instance
  first ran with this limit if that is later. One use of a share link by anybody
  ends it for good. The app and the CLI say the date when a pin is published, the CLI
  also when there is none, and
  `kunai claim <link>` or the app's button keeps the pin.
- A pin's own page is only for its owner and does not count as opening it.
- A client links the pin that holds the list of its owner's pins to itself, so that
  it stays (see [The account pin](protocol.md#the-account-pin)).

`accounts` says who may publish at all:

- `"optional"`: anyone.
- `"required"`: only pins linked to an account. The app links each pin before it
  publishes; with the CLI, `kunai publish --account`. An account is still only a key, so this
  names who published what, and keeps nobody out.
- `"listed"`: only accounts the operator gave a plan with `kunai-server plan set`.
