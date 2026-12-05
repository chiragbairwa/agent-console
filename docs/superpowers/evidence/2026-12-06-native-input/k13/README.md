# K13 file drop on Xvfb

The test used the same private lab and release executable as [L5](../l5/README.md). SHA-256 of the tested executable is `eedaabecf5679118b5219a7c08fe02188fd495f58b0efbcd0fbb6c010e7c5e6d`.

The [X11 source fixture](xdnd-file-source.c) owned `XdndSelection` on the private display. It moved the pointer to the terminal and sent XDND v5 Enter and Position messages to the Agent Console window. It served the percent-encoded URI as `text/uri-list` in response to the app's SelectionRequest, waited for acceptance, sent Drop, and received a successful Finished message. The fixture exchanges XDND messages directly. The run covered the X11 drop handler in both the canvas tile and the focus terminal.

Both raw captures matched this shell word followed by one ASCII space, with bracketed mode disabled:

```text
'/tmp/ac-input-parity.Run1Rq/advisor/space'\''s café #$ file.txt'
```

Parsing the captured bytes as shell words yielded the single original absolute path. The `.fixture` file records the dropped file's sentinel content. The captures contain only the quoted path and its separator. Each drop also advanced `lastUserInputAt`.

Compile the source with `cc -std=c11 -Wall -Wextra -Werror xdnd-file-source.c -lX11 -o xdnd-file-source`. On a private Xvfb display, pass the display name, app window ID, terminal coordinates relative to that window, and a file URI. Python's `Path.as_uri()` encodes the fixture filename. The `.xdnd.log` files show the exchange. The `.bin` files contain the raw captures, and the JSON records give the byte comparisons and timestamps.

Verify the evidence with `sha256sum --check --strict SHA256SUMS` from this directory.
