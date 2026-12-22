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

Every block counts once per pin however many versions use it, so a
repository with many versions of a few changed files costs little more
than one version.

## Who gets which plan

- An **account** is the profile key derived from your seed. Pins are not
  linked to it unless you link them: `kunai claim <link>`, or
  `kunai publish --account`. Linking is per pin and needs both the pin key
  and the account key; `kunai unclaim <link>` undoes it.
- A **linked pin** gets its account's plan. An **unlinked pin** gets the
  default plan.
- The operator assigns plans: `kunai-server plan set <account> <plan>`.
  An account nobody assigned is on the default plan.

`kunai account` (or "Your pins" in the browser) shows your plan, its
limits and what your linked pins store. `kunai-server plan usage <id>`
shows the same for any pin or account; `kunai-server plan list` lists the
plans and the accounts with an assigned plan.

## What happens at a limit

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
