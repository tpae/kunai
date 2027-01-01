# Reporting a security problem

Please [report it in private on GitHub](https://github.com/tpae/kunai/security/advisories/new). Do not open a public issue, and do
not put a real share link, seed or key in a report: a pin made for the purpose will do.

Say what you did, what happened, and what you expected. A script or a failing test
is the best report. If you hear nothing in five days, write again in the same report.

## What counts

- Anything that opens sealed content, names or titles without a key for them.
- Forging or replaying a record, a grant or a command.
- A share link that opens more than it covers, or goes on opening after it ended.
- A token, key, seed, link path or client address in a log, an error, a metric or an
  answer.
- Active content from a pin, or a request to a third party from the app.
- A crash, a hang, or a request that costs the server far more than it cost to send.
- A release or an installer that puts something else on a machine than this repository builds.

## What is known

[docs/threat-model.md](docs/threat-model.md) says what kunai does not protect against. The largest is that the web app
trusts the instance that serves it. It also lists the [known limitations](docs/threat-model.md#known-limitations) and the
[open questions about the cryptography](docs/threat-model.md#open-questions-about-the-cryptography), which
nobody outside the project has reviewed yet.

## What you may do

Test against an instance of your own; one command starts it ([README.md](README.md#run-your-own)). On somebody
else's, use only pins you made, do not read or remove other people's, and do not flood
it.

Only the newest version gets fixes.
