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

`lobby.top` answers `{ scores, next }` and `lobby.rooms` answers `{ rooms, next }`; `next` is `null` on the last page. In a page of your own, use the address of your server in the script line.

Another player joins with `lobby.join("snake", { code: "KXTR" })`. `lobby.join("snake", { public: true })` makes a room that `lobby.rooms("snake")` lists. `client/lobby.d.ts` has the types and `example/` a complete game of ten seconds: `python3 -m http.server 8000 --directory example` next to `lobbybox serve --game taprace --origin http://localhost:8000 --rules example/rules.toml`.

**Two kinds of messages.** `room.send(data)` is for what must arrive: a move, a shot, a line of chat. Every one arrives, once, in the order they were sent, also when the connection breaks for a moment and comes back. The library numbers them, the server confirms them and the library sends again what was not confirmed. They go out at most 20 a second; more wait in line, and the line holds 500. When it is full `send` answers `false` and the room emits `problem` with the type `queue`: nothing is thrown away without the game being told. `room.waiting` is the number that wait. `room.state(data)` is for where am I now, such as a position every frame: only the newest counts, and an older one that did not go out yet is skipped. A state that is sent after a move arrives after it. Both take a receiver as second argument.

A message can be refused for good: it holds a link, or the one player it is for is not there. The library then takes it out of the line, goes on with the next and emits `refused` with the data, the type and the reason (and `problem`). `send` answers `false` and emits `problem` at once for a message that is longer than the server takes (`too_big`) and for a receiver that is not `"all"`, `"host"` or the number of a player (`receiver`). The promise is for what a player sends: what the others send while a player is away is not replayed.

The server slows a socket that sends more than 30 messages or 32 KB a second by dropping the surplus and telling the sender each time (`rate`); the library sends again what was dropped. It turns an address away for ten seconds only when a socket sends ten times that.

**Reload.** The library keeps the code and the secret of the place, and the messages that still wait in the line, in the session storage of the tab. `lobby.resume("snake")` takes the place back and answers the room, or `null` when there is nothing to take back: call it when the page starts. A player who reloads is the same player, also as host (the host role that moved on during the absence comes back), the others stay in the same room, and what had not gone out yet goes out now. `lobby.join("snake", { code })` with the code of the place that the tab holds does the same. A tab that is closed forgets it. When a second tab holds the same place, as a copied tab does, the newest takes it: the older one emits `close` with the reason `elsewhere` and does not try again.

What a room does:

- A room has a code of four letters. Whoever made it is host.
- A player who loses the connection keeps the place for 60 seconds and comes back by itself with the secret of the first join; the name is never enough. A room where nobody is present waits for its people: it keeps its code, its state and the places for 30 minutes (`--sleep`), and whoever comes with the code in that time gets in. When the room is full, the place of a player who has been gone for more than 60 seconds goes to the newcomer, the longest gone first: a friend who closed the window and opens the link in another browser waits a minute at most. The maker's place is never given away. So a maker who was alone, closed the window and opens the link elsewhere takes a second place, and a game for two is then full for a friend until the first place ends, after up to 30 minutes. At most 200 rooms sleep at the same time (`--max-sleeping`), the oldest go first. A sleeping room is not in the list of public rooms, and it makes way when its address, or the server, is at its limit of rooms and another one is wanted. The server notices a connection that went silent after 15 seconds (it pings every 5): until then the others see no change. Then they see the player away and, when it was the host, the role passes to the next player who is present.
- What a player sends while the connection is down goes out when it is back. What the others send in that time is not replayed: the library emits `reconnected` and `room.lastSeq` holds the number of the last message that came, so a game sends its state again when it sees `reconnected`, `back` or `join`.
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

A page with TLS can only use `wss`, so put a proxy in front. This Caddyfile is enough:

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
    command: ["serve", "--game", "snake", "--origin", "https://snake.example", "--trust-proxy", "10.213.78.0/24"]
    ports: ["127.0.0.1:7878:7878"]
    volumes: ["lobbybox:/home/nonroot"]
    networks: [lobby]
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    healthcheck:
      test: ["CMD", "/usr/local/bin/lobbybox", "health"]
      interval: 30s
      timeout: 5s
networks:
  lobby:
    ipam:
      config:
        - subnet: 10.213.78.0/24
volumes:
  lobbybox:
```

The network has a fixed range, and `--trust-proxy` names that same range, so the proxy is trusted whatever Docker hands out elsewhere: a proxy on the host reaches the published port from the gateway of the network (10.213.78.1), a proxy in a container of the same network from its own address. Change both lines together when 10.213.78.0/24 is taken. Keep the published port on `127.0.0.1`: whoever reaches it directly from that network can name any address.

### Limits

| What | Default | Option |
|---|---|---|
| Size of a message | 16 KB, checked before it is read | `--max-message` |
| Messages and bytes a second, per socket | 30 and 32 KB | `--rate`, `--bytes-per-second` |
| Connections, rooms, joins a minute, one address (the address from the proxy when you named one) | 64, 16, 60 | `--per-address`, `--rooms-per-address`, `--joins-per-minute` |
| Rooms and connections in all | 5000 and 4096 | `--max-rooms`, `--max-connections` |
| Place kept after a lost connection, and a room with nobody present | 60 seconds, 30 minutes | `--hold`, `--sleep`, `--max-sleeping` |

A socket that goes far over its rate (ten times) is closed and its address is turned away for ten seconds; the library comes back by itself. An address that tries ten wrong room codes, or ten wrong secrets, in a minute is turned away for a minute. A player who comes back to a room that is gone, as after a restart of the server, is not counted. Everybody behind one address shares these limits. The program makes its refusals in one shape: see [docs/errors.md](docs/errors.md). The interface is described in [docs/openapi.json](docs/openapi.json) and the messages on the socket in [docs/protocol.md](docs/protocol.md).

### Privacy

No address is written to disk or to the log. A score has a game, a name, a value and a time; scores older than `keep_days` are removed.

### Speed

The server adds little to the time of the network. On one processor core a message goes to the room and back in under 1 ms at the median, and 99 of 100 in under 6 ms. The other rooms keep that while 1200 connections flood the server, send garbage or join and vanish, and the program stays under 50 MB of memory.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md). `client/` holds the library in TypeScript and `example/` a small game.

## License

[MIT](LICENSE)
