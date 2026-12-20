# Scripts

| Script | Where to run | What it does |
| --- | --- | --- |
| `kubo-offline.sh start\|stop` | Anywhere with Docker | Kubo in Docker, `--offline`, RPC on 127.0.0.1:5001, gateway on 127.0.0.1:8088 |
| `m1-offline.sh` | Anywhere with Docker | Milestone 1 without a network: vectors, wasm32 build, Kubo interop, private pin published straight to Kubo then read back through Kubo's gateway |
| `exit-test.sh` | **A server with a public IP** | The real exit test against public IPFS gateways |
| `ipns-measure.sh` | **A server with a public IP**, for a week | Milestone 2: how fast and how reliably IPNS resolves from outside |
| `test-all.sh` | Anywhere with Docker | Every automated test in the repository |

## The real exit test (milestone 1)

This was **not run** in the sandbox the project was built in, which has no
IPFS network. It needs:

- A Linux server with a public IP, Rust, and Kubo 0.39 or newer **online**
  (not `--offline`), with TCP and UDP 4001 open to the internet.
- Kubo's RPC on 127.0.0.1:5001, or set `KUNAI_KUBO_API`.

```bash
scripts/exit-test.sh publish
```

This writes a private pin straight into the server's Kubo node (version 1,
version 2, a revoke, version 3) and saves `exit-test.json`. No kunai server is
involved. Then, ideally from a different machine with `exit-test.json` copied
over:

```bash
scripts/exit-test.sh fetch https://ipfs.io
scripts/exit-test.sh fetch https://dweb.link
scripts/exit-test.sh fetch https://trustless-gateway.link
```

`fetch` retries each request for up to 30 minutes (`KUNAI_WAIT` seconds) while
the DHT catches up. Passing means: the IPNS record and every block came back
through a public gateway, every hash and signature verified with kunai-core,
the pin decrypted locally, the pre-revocation link key fails, and version 3
cannot be read with anything from before the revoke.

`exit-test.json` holds the link keys of a throwaway test pin. Delete it after.
