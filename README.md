<img src=".github/logo.svg" width="72" height="72" alt="">

# lobbybox

Rooms and high scores for small browser games from one program and a few lines of JavaScript.

Not released yet.

## Install and update

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- lobbybox
```

Run the same command again to update. With Homebrew: `brew install umpty/tap/lobbybox` and `brew upgrade`. As a container: `docker compose pull && docker compose up --detach` with the file below. There is no Windows build.

## Usage

Start the server for one game, naming the address its page is served from:

```sh
lobbybox serve --game snake --origin https://snake.example
```

Add one script to the page and call `join`:

```html
<script src="https://lobby.example/lobby.js"></script>
<script>
  const room = await lobby.join("snake");          // room.code is "KXTR"
  room.on("message", (from, data) => move(from, data));
  room.send({ x: 4, y: 7 });
  await lobby.score("snake", 1840);
  const top = await lobby.top("snake", { days: 7 });
</script>
```

Another player joins with `lobby.join("snake", { code: "KXTR" })`. `lobby.join("snake", { public: true })` makes a room that `lobby.rooms("snake")` lists. `client/lobby.d.ts` has the types and `example/` a complete game of ten seconds, started with `python3 -m http.server 8000 --directory example` next to `lobbybox serve --game taprace --origin http://localhost:8000 --rules example/rules.toml`.

What a room does:

- A room has a code of four letters. Whoever made it is host. When the host is gone the role passes to the next player who is present, at once.
- A player who loses the connection keeps the place for 60 seconds and comes back by itself with the secret of the first join. The name is never enough.
- A message goes to `all` (the sender too, with a number that is the same for everybody), to the `host` or to one player.
- A room that is empty is gone. Nothing of a room is written to disk.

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

Names come from a fixed list ("Calm Fox") unless you start with `--free-names`, which allows 16 letters, digits, spaces, hyphens and underscores. Messages that hold a link are not passed on unless you start with `--allow-links`. This looks at what a program can see: it does not read a text that was written to get around it.

### Owner page

`/admin` shows rooms, use and scores, and removes a score. It asks for a key, which the server wrote to `admin.key` in its data directory on the first start, readable by you only. The page keeps the key in memory and nowhere else.

### Copy and restore

```sh
lobbybox backup scores.db
lobbybox restore scores.db
```

`backup` works while the server runs. `restore` names what it replaces, asks (or takes `--yes`) and keeps the earlier database as `lobbybox.db.before-restore`. A file that is not a sound database of this program is refused before anything changes.

### Behind Caddy

A page with TLS can only use `wss`, so put a proxy in front. This Caddyfile was tried, with a socket opened through it:

```
lobby.example {
	reverse_proxy 127.0.0.1:7878
}
```

Start the server with `--behind-proxy` so that limits count the real address from `X-Forwarded-For`, and only then: otherwise anybody could name another address.

### Container

```yaml
services:
  lobbybox:
    image: ghcr.io/umpty/lobbybox:latest
    command: ["serve", "--game", "snake", "--origin", "https://snake.example", "--behind-proxy"]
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
| Connections, rooms, joins a minute, one address | 64, 16, 60 | `--per-address`, `--rooms-per-address`, `--joins-per-minute` |
| Rooms and connections in all | 5000 and 4096 | `--max-rooms`, `--max-connections` |
| Place kept after a lost connection | 60 seconds | `--hold` |

A socket that keeps going over its rate is closed and its address is turned away for a minute, and so is an address that tries ten wrong room codes in a minute. Everybody behind one address shares that. The program makes its refusals in one shape: see [docs/errors.md](docs/errors.md). The interface is described in [docs/openapi.json](docs/openapi.json) and the messages on the socket in [docs/protocol.md](docs/protocol.md).

### Privacy

No address is written to disk or to the log. A score has a game, a name, a value and a time; scores older than `keep_days` are removed.

### What it measured

Tested here: a room of two players lost nothing and answered in under 1 ms at the median with nobody else on the server. With 1000 sockets that send as fast as they can and never read, 100 more that send garbage and 100 that join and vanish, all from their own addresses, on one processor of a container, the players of 20 other rooms saw a median of 0.5 to 1.7 ms, a 99th percentile of 27 to 44 ms and a slowest message of 56 to 74 ms (three runs, on a busy Mac, see [docs/brief.md](docs/brief.md)). Memory stayed under 70 MB. What was not measured: real phones, a real network and other people's games.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md). `client/` holds the library in TypeScript, `e2e/` the tests in three browser engines and `examples/load.rs` the program that plays well behaved, slow, lying and vanishing players.

## License

[MIT](LICENSE)
