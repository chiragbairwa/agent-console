# Agent Console native v0.2.0 (preview)

The native app now shows the whole console, not one terminal. This is a preview. The current app (v0.7.0) does not change.

## New

- **Canvas:** one box for each worker, with a live terminal. Drag a title bar to move a box. Drag the grip to resize it. Drag the background to pan. Use the wheel to zoom. Fit All, and the keys F, A, Esc and 1 to 9.
- **Focus mode:** double-click a title bar. Full-size terminal with 5000 lines of history, paste, the details panel, Interrupt, Open in VS Code, Stop or Resume. Shift+Esc goes back to the map.
- **Needs You:** Allow, Deny, Answer and Open.
- **Command bar:** plain text goes to the advisor. `@name text` goes to one worker. A selection gets the text.
- **Activity and Selection** in the side panel.
- **Tray:** Open Agent Console, Open in Browser, Retry, Quit. The tray title shows the number of needs. Closing the window keeps the app.
- The app starts the console server when it does not run. A second start shows the first window.
- **Open in Browser** for the screens that are not native yet (Flow, Hosts, Add Worker, Send to Host, Files).

## Measured on Linux

- 6 workers with fast output: about 97 MB of memory and 2% of one CPU core. The current app uses about 513 MB and 48%.
- Idle: 0% CPU. Only the boxes on screen stream.
