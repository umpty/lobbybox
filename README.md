<img src=".github/logo.svg" width="72" height="72" alt="">

# lobbybox

Rooms and high scores for small browser games from one program and a few lines of JavaScript.

Not released yet.

## Install and update

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- lobbybox
```

Run the same command again to update. With Homebrew: `brew install umpty/tap/lobbybox` and `brew upgrade`. As a container: see below. There is no Windows build. Before the first release, build it with `cargo build --release`: the program is `target/release/lobbybox`.

## Usage

Start the server for one game, naming the address its page is served from, letter for letter as the address bar shows it (`http://localhost:8000` and `http://127.0.0.1:8000` are two origins):

```sh
lobbybox serve --game snake --origin http://localhost:8000
```

It listens on `127.0.0.1:7878`. Another device on the network needs `--listen 0.0.0.0:7878`. Add the script to the page and call `join`:

```html
<script src="http://localhost:7878/lobby.js"></script>
<script type="module">
  const room = await lobby.join("snake");
  console.log(room.code);
  room.on("message", (from, data) => console.log(from, data));
  room.send({ shot: "left" });
  room.state({ x: 4, y: 7 });
  await lobby.score("snake", 1840);
  const { scores } = await lobby.top("snake", { days: 7 });
  console.log(scores);
</script>
```

This block is run as it stands by the browser tests. `lobby.top` answers `{ scores, next }` and `lobby.rooms` answers `{ rooms, next }`; `next` is `null` on the last page. In a page of your own, use the address of your server in the script line.

Another player joins with `lobby.join("snake", { code: "KXTR" })`. `lobby.join("snake", { public: true })` makes a room that `lobby.rooms("snake")` lists. `client/lobby.d.ts` has the types and `example/` a complete game of ten seconds: `python3 -m http.server 8000 --directory example` next to `lobbybox serve --game taprace --origin http://localhost:8000 --rules example/rules.toml`.

**Two kinds of messages.** `room.send(data)` is for what must arrive: a move, a shot, a line of chat. Every one arrives, once, in the order they were sent, also when the connection breaks for a moment and comes back. The library numbers them, the server confirms them and the library sends again what was not confirmed. They go out at most 20 a second; more wait in line, and the line holds 500. When it is full `send` answers `false` and the room emits `problem` with the type `queue`: nothing is thrown away without the game being told. `room.waiting` is the number that wait. `room.state(data)` is for where am I now, such as a position every frame: only the newest counts, and an older one that did not go out yet is skipped. A state that is sent after a move arrives after it. Both take a receiver as second argument.

The server slows a socket that sends more than 30 messages or 32 KB a second by dropping the surplus and telling the sender each time (`rate`); the library sends again what was dropped. It turns an address away for ten seconds only when a socket sends ten times that.

**Reload.** The library keeps the code and the secret of the place in the session storage of the tab. `lobby.resume("snake")` takes the place back and answers the room, or `null` when there is nothing to take back: call it when the page starts. A player who reloads is the same player, also as host (the host role that moved on during the absence comes back), and the others stay in the same room. `lobby.join("snake", { code })` with the code of the place that the tab holds does the same. A tab that is closed forgets it. The secret is in session storage, which the handbook of this project does not allow for session tokens, because a script of the page can read it; here it is the key of one place in one game room and lives as long as the tab.

What a room does:

- A room has a code of four letters. Whoever made it is host.
- A player who loses the connection keeps the place for 60 seconds and comes back by itself with the secret of the first join. The name is never enough. The server notices a connection that went silent after 15 seconds (it pings every 5): until then the others see no change. Then they see the player away and, when it was the host, the role passes to the next player who is present.
- What a player sent while the connection was down is sent when it is back. What the others sent in that time is not replayed: the library emits `reconnected` and `room.lastSeq` holds the number of the last message that came, so a game sends its state again when it sees `reconnected`, `back` or `join`.
- A host whose tab is hidden keeps the role as long as the connection answers: it is not given away because of a hidden tab.
- A message goes to `all` (the sender too, with a number that is the same for everybody), to the `host` or to one player. Within a room the order is the same for everybody. Nothing of a room is written to disk, and a room that is empty is gone.

The rules of a game are a file, one table per game:

```toml
[snake]
min = 0
max = 5000
per_minute = 6
repeat_seconds = 600
max_players = 8
keep_days = 365
```

```sh
lobbybox serve --game snake --origin https://snake.example --rules rules.toml
```

A score outside `min` and `max`, too many in a minute from one name, or the same value again within `repeat_seconds` is refused. **A list of scores is for fun.** The game runs at the player, so anybody who can send a request can send a score that is within the rules. The rules keep out nonsense, not cheaters.

Names come from a fixed list of 400 ("Calm Fox") unless you start with `--free-names`, which allows 16 letters, digits, spaces, hyphens and underscores. With the list, strangers share names: two players called Calm Fox are one line on the list of best scores, and a name that others use can use up its scores of a minute. A game that wants a list that belongs to its players should use `--free-names`. Messages that hold a link are not passed on unless you start with `--allow-links`. This looks at what a program can see: it does not read a text that was written to get around it.

### Owner page

`/admin` shows rooms, use and scores, and removes a score. It asks for a key, which the server wrote to `admin.key` in its data directory on the first start, readable by you only: `lobbybox admin-key` prints it, in a container `docker compose exec lobbybox /usr/local/bin/lobbybox admin-key`. The page keeps the key in memory and nowhere else. It says when the database cannot be written, for example because the disk is full; the server logs it too, once a minute.

### Copy and restore

```sh
lobbybox backup scores.db
lobbybox restore scores.db
```

`backup` works while the server runs. `restore` names what it replaces, asks (or takes `--yes`) and keeps the earlier database as `lobbybox.db.before-restore-<time>`. Nothing that was kept is ever removed, so restoring a kept file brings back exactly what was there before. A file that is not a sound database of this program is refused before anything changes; a present database that is damaged is put aside as `lobbybox.db.damaged-<time>` and the restore goes on.

### Behind Caddy

A page with TLS can only use `wss`, so put a proxy in front. This Caddyfile was tried, with a socket opened through it:

```
lobby.example {
	reverse_proxy 127.0.0.1:7878
}
```

Start the server with `--trust-proxy 127.0.0.1`, the address of the proxy as the server sees it (a network such as `172.16.0.0/12` also works, repeat the option for more). Then the limits count the address that the proxy passes on in `X-Forwarded-For`, for connections as well as for joins. A header from any other address is not believed. Without the option every player counts as the address of the proxy, and the server says so in its log when nearly all connections come from one address.

### Container

```yaml
services:
  lobbybox:
    image: ghcr.io/umpty/lobbybox:latest
    command: ["serve", "--game", "snake", "--origin", "https://snake.example", "--trust-proxy", "172.16.0.0/12"]
    ports: ["127.0.0.1:7878:7878"]
    volumes: ["lobbybox:/home/nonroot"]
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    healthcheck:
      test: ["CMD", "/usr/local/bin/lobbybox", "health"]
      interval: 30s
      timeout: 5s
volumes:
  lobbybox:
```

### Limits

| What | Default | Option |
|---|---|---|
| Size of a message | 16 KB, checked before it is read | `--max-message` |
| Messages and bytes a second, per socket | 30 and 32 KB | `--rate`, `--bytes-per-second` |
| Connections, rooms, joins a minute, one address (the address from the proxy when you named one) | 64, 16, 60 | `--per-address`, `--rooms-per-address`, `--joins-per-minute` |
| Rooms and connections in all | 5000 and 4096 | `--max-rooms`, `--max-connections` |
| Place kept after a lost connection | 60 seconds | `--hold` |

A socket that goes far over its rate (ten times) is closed and its address is turned away for ten seconds; the library comes back by itself. An address that tries ten wrong room codes, or ten wrong secrets, in a minute is turned away for a minute. A player who comes back to a room that is gone, as after a restart of the server, is not counted. Everybody behind one address shares these limits. The program makes its refusals in one shape: see [docs/errors.md](docs/errors.md). The interface is described in [docs/openapi.json](docs/openapi.json) and the messages on the socket in [docs/protocol.md](docs/protocol.md).

### Privacy

No address is written to disk or to the log. A score has a game, a name, a value and a time; scores older than `keep_days` are removed.

### What it measured

Tested here: a room of two players lost nothing and answered in under 1 ms at the median with nobody else on the server. With 1000 sockets that send as fast as they can and never read, 100 more that send garbage and 100 that join and vanish, all from their own addresses, on one processor of a container, the players of 20 other rooms saw a median of 0.5 to 1.7 ms, a 99th percentile of 27 to 44 ms and a slowest message of 56 to 74 ms (three runs, on a busy Mac, see [docs/brief.md](docs/brief.md)). Memory stayed under 70 MB. These numbers were taken in a container of three processors. A reviewer with one processor for each of server, attackers and prober, after the limits were changed to slow a socket down, found with the same flood a median of 0.2 to 0.4 ms, a 99th percentile of 5 to 40 ms and a slowest message of 11 to 51 ms, and with nobody else on the server a 99th percentile of about 40 ms, which is the busy Mac and not the server. Over a line with 80 ms there and back a message took 125 ms before the server stopped holding back small packets and 82 ms after (the reviewer's measurement). What was not measured: real phones, a real network and other people's games.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md). `client/` holds the library in TypeScript, `e2e/` the tests in three browser engines and `examples/load.rs` the program that plays well behaved, slow, lying and vanishing players.

## License

[MIT](LICENSE)
