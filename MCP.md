# Local MCP automation

Synthesis implements MCP protocol version 2024-11-05 over standard input
and output using newline-delimited JSON-RPC 2.0 messages. Enable it with
`synthesis --mcp` (Debian package), the AppImage followed by `--mcp`,
or `./run.sh --mcp` from the source checkout. A graphical GTK session
is required. Only one Synthesis instance can use a D-Bus session at a time.

The interface is opt-in and does not start a network service. Use it with
trusted local clients: calls can load files, change application settings,
write screenshots and persist track assignments with the permissions of
the running user. Use isolated XDG data and a private D-Bus session for
automated tests rather than the user's live instance.

Example request sequence (send each request as a single line, waiting
for its response before sending the next request):

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"local-test","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"state","arguments":{}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"screenshot","arguments":{"width":1280,"height":960}}}
```

`tools/list` is the authoritative tool catalog and provides argument schemas.

| Tool or group | Purpose |
|---|---|
| state | Inspect screen, transport, practice and overlay state |
| screenshot | Off-screen PNG render, optionally written to a local path |
| present_parity | Compare legacy and layered rendering at a paused instant |
| open | Load supported local music files |
| key, click, move, scroll | Exercise the application input handlers |
| goto, wait | Navigate to a screen or allow the main loop to progress |
| parts_prepared, parts_set_prepared_* | Inspect and edit prepared track assignments |
| parts_native_markup | Inspect part-assignment metadata |
| compose | Write a piece with the built-in melody network and add it to the library (optionally open it) |
| melody_concurrent, notation_user_notes | Change specific persistent preferences |

The reader validates requests and dispatches application calls to the GTK
main loop. Requests have a 64 KiB limit; queues, pending waits and output
storage are bounded. Screenshots are serialized through a capture worker.
Use the advertised schemas and inspect errors; do not assume that background
actions can bypass an active modal. MCP does not replace physical MIDI
and display testing. There is no language model or network API. The `compose` tool runs the built-in melody network, a small local
neural network.
