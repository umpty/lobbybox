# Architecture

## Context

Browsers of players connect to one program over HTTP and WebSocket, usually through a proxy that does TLS. The program keeps rooms in memory and scores in a SQLite file in its data directory. The owner reaches it with a page and with `lobbybox backup` and `restore`.

## Components

| Component | Responsible for | May depend on |
|---|---|---|
| `server`, `http` | accepting connections, the router, headers, answers | everything below |
| `socket` | one task per WebSocket: first message, pace, closing | `room`, `hub`, `limits`, `protocol` |
| `room` | one task per room: players, host, order, holding places | `names`, `protocol`, `limits` (bucket) |
| `hub` | the table of rooms by code | `room`, `codes` |
| `limits` | per address counters, buckets, turning away | nothing |
| `store` | the one owner of every query, in its own thread | `rules` |
| `protocol`, `names`, `codes`, `rules`, `config` | pure rules | nothing |
| `cli` | commands, backup and restore | `server`, `store` |

## Concurrency

Tokio with threads for the sockets. Each room is one task that owns its players and receives commands through a bounded queue. Each socket has one task and one outbox of limited size; the room puts text in the outbox with `try_send` and treats a full outbox as a lost player. The database is used by one thread with a queue of 512 jobs: a full queue answers 503 with `Retry-After`. The table of rooms and the table of addresses are behind one mutex each and are held for the length of a map lookup.

## Data

Scores: game, name, value, time (seconds since 1970), in one table of SQLite with `user_version` 1, journal in WAL mode and `synchronous=FULL`. A newer version is refused. `lobbybox.db.before-restore` is what a restore replaced. `admin.key` is the key of the owner. Nothing else is stored.

## Flows

Join: socket task reads the first message (limited), takes a place at the bucket of the address, finds or makes a room (a slot per address), sends `join` to the room and waits for its answer; the room sends `joined` to the new outbox before it tells the others. Coming back: the room finds the player by the secret, swaps the outbox (the old one is dropped, which closes the old socket) and tells the others. Losing a connection: the socket task tells the room, the room marks the player away, passes on the host role at once, and removes the player when the hold time ends. When nobody is present the room sleeps: every place is kept until the sleep time ends, at most 200 rooms sleep, and the one that has slept longest goes first, also to make way for a new room of its address or of a full table. A room that everybody left is removed at once. In a full room a newcomer gets the place that has been empty longest and longer than the hold time, never the maker's. After a gap shorter than the hold time the other places end when they would have ended.

Messages: the library numbers what has to arrive, the room passes each number once and in order and confirms it, and the library sends again what was not confirmed. A message that is refused for good uses up its number. The line and the place are kept in the session storage of the tab, so both survive a reload.

## Threats

See the entry points in [brief.md](brief.md). The assets are the availability of the rooms of other games, the scores, the key of the owner and the places of players.

## Constraints

Linux and macOS. Budgets in [brief.md](brief.md), for one processor.

## Design tokens

`web/admin.css` and `example/game.css` hold the tokens of the Console theme, in a dark and a light colourway that follow the system.
