# L5 paste and typing on Xvfb

The release desktop executable was built from `bb3e9abe2e99604fdbba7491e439e8f8ecd9b9ea` with `cargo build --locked --release -p ac-ui --bin agent-console-desktop -j 4`. Its SHA-256 was `eedaabecf5679118b5219a7c08fe02188fd495f58b0efbcd0fbb6c010e7c5e6d`.

The app opened the Advisor focus terminal on a private Xvfb display with a temporary HOME, config, runtime directory, tmux socket and loopback port. The [fake Claude agent](../fake-agent.py) used a raw PTY. It read the lab's `paste-mode` file and issued DECSET or DECRST 2004 before capturing stdin. For each paste, xclip owned CLIPBOARD, and a separate xclip read verified the UTF8_STRING payload. The clipboard read left the captured bytes and worker timestamp unchanged. XTest then sent Ctrl+Shift+V via `native/scripts/xdo.py`. The before and after timestamp came from the Advisor record in `GET /api/state`.

| Action | Exact PTY bytes in escaped form | `lastUserInputAt` before → after |
|---|---|---|
| Paste with mode 2004 on | `\x1b[200~bracket café\rsecond\rthird\x1b[201~` | absent → 1796498265151 |
| Paste with mode 2004 off | `plain\rnext` | 1796498265151 → 1796498265878 |
| Type `q` | `q` | 1796498265878 → 1796498266149 |

The `.clipboard` files contain the original payloads. The `.bin` files contain the raw PTY captures. The JSON records contain expected and actual byte sequences in hex and the sampled timestamps. The xclip logs record the selection requests.

Verify the evidence with `sha256sum --check --strict SHA256SUMS` from this directory.
