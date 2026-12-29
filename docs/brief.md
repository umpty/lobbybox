# Brief

| Field | Value |
|---|---|
| Size | application |
| Blueprint | [service.md](https://github.com/umpty/handbook/blob/main/blueprints/service.md) |
| Stack | rust, with a small client in typescript |
| Owner | ssl |

## Problem

A small browser game, such as one that two children play in the same room, needs rooms and a list of high scores. Large game servers exist, and libraries exist, but nothing that a game without a back end of its own can use by adding one program and a script.

## Users

People who write a small game in JavaScript and can run one program on a cheap server or at home. They know HTML and a little JavaScript, and nothing about servers beyond starting one.

## Prior art

Run on 2026-12-29 in containers of 1 processor and 2 GB, on an arm64 machine.

| Tool | Used or read | Gets right | Gets wrong | We take |
|---|---|---|---|---|
| Colyseus 0.16 and 0.17 | Used: a room server of six lines and a client of ten | Rooms work at once, the client library is good | A framework: you write and host a Node server. The client and the server packages must have the same minor version: with the newest of each, `joinOrCreate` failed on `undefined.name` until both were pinned to 0.16 (two attempts). Rooms are joined by an opaque identifier, there are no scores | The idea that one room is one owner of its state |
| Nakama 3.22 | Tried: the image of Heroic Labs and PostgreSQL | Complete, scores included | The image is for x86-64 only and did not start on this machine (`exec format error`); it needs a PostgreSQL or CockroachDB server and accounts. Judged from its manual | Leaderboards that are a list per period |
| Talo | Read, its manual | Scores, statistics, self hosted | A complete back end with a dashboard and accounts, for studios | Periods of days on the list |
| Trystero | Read, its manual and issue 219 | No server at all | No scores and nobody who decides; relies on public servers of others; fails when the clock of a device is off | The code of a room as the way to meet |
| gamend | Read | Lobbies, scores, chat | Accounts for everybody and a PostgreSQL server, in Elixir | Nothing |

## What makes this one worth using

1. From nothing to two players in one room is one program, one script and `join`: no account, no database server, no code on the server. The end to end test does it in three browser engines. A stranger doing it in under five minutes was not measured.
2. It is built to be put on the internet by somebody who does not run servers: every limit has a default (size of a message, speed of a socket, connections, rooms and joins of an address, rooms in all), refusals are cheap, and what a stranger can take is limited before it is known who the stranger is.
3. It keeps little: rooms live in memory and leave nothing; the database holds scores and nothing else, no address.

## Stack

Rust: many rooms change at the same time and one static binary has to be enough ([stack.md](https://github.com/umpty/handbook/blob/main/stack.md), step 3). tokio, axum for the upgrade and hyper for the connection, SQLite through rusqlite. The browser library is TypeScript compiled to one file that the program serves.

## Scope

- `lobbybox serve`, `backup`, `restore`, `health`, `completions`, `man`.
- Rooms with a code of four letters, public rooms, host, coming back within a hold time, messages to all, the host or one player, in one order per room.
- Scores per game and period, rules per game, a page for the owner, a container image, the library and one example game.

## Non goals

- Accounts, chat, payment, matching by strength, physics on the server, voice.
- Stopping cheating: a score comes from the player's computer.
- TLS in the program: a proxy does that.
- Windows.
- Rooms that survive a restart of the server.

## Updates

A new version replaces the program. The database has a version number and a program refuses a database of a newer version. Rooms are lost in a restart; players see the room close with the reason `gone`.

## Budgets

Measured on 2026-12-29 in a container of three processors with the server pinned to one core, the attackers to another and the prober to a third, on a Mac that was busy with other work. Not a quiet machine, and not repeated after the limits of the second round (soft and hard rates, a ban of ten seconds). A reviewer measured the same with one processor for each of server, attackers and prober: median 0.5 to 1.3 ms, 99th percentile 14 to 29 ms, slowest 42 to 84 ms.

| Budget | Target | Measured by |
|---|---|---|
| Delay of a message in a room while 1000 sockets send and never read, 100 send garbage and 100 vanish, each from its own address | 99th percentile under 50 ms | `examples/load.rs`: three runs, 27, 36 and 44 ms; the slowest message 56, 68 and 74 ms, so the slowest is not under 50 ms |
| The same with nobody else on the server | median under 1 ms | builder: 0.3 to 0.6 ms, 99th percentile 3 to 10 ms. Reviewer (one processor each for server and prober, busy Mac): median 0.31 and 0.37 ms, 99th percentile 36 and 41 ms, slowest 38 and 41 ms. The 99th percentile of this setup is about 40 ms with or without an attack, so it measures the Mac and the pings, not the server |
| Delay of a message over a line with 80 ms there and back (reviewer, two players sending, one listening) | not more than the line plus a few ms | before `TCP_NODELAY`: median 125 ms, 90th percentile 158 ms; with it: 82 and 83 ms. Set on every accepted connection; not measured again here |
| Memory with those 1200 sockets | under 100 MB | 19 to 67 MB resident |
| A score that was answered is not lost on `kill -9` | none lost | `tests/cli/persistence.rs` |

## Entry points

| Input | Defended against |
|---|---|
| A TCP connection | At most 4096 at the same time, 64 for one address (the address that a named proxy passes on, or the address of the connection), none for an address that was turned away. A request that does not end is cut after 5 seconds. Headers are limited to 16 KB. Refused at the door, before a single byte is read |
| The upgrade to a socket | `Origin` must be one of the allowed ones, case folded, nothing else (RFC 6455 section 10.2); a program outside a browser can invent it, so this is no protection against cheating |
| The first message | Within 5 seconds, at most 1 KB, only `join` or `back`. Until it is valid nothing is allocated for a room |
| Later messages | 16 KB at most, checked from the header of the frame before the content is read; text only and valid UTF-8; over 30 a second or 32 KB a second the message is dropped and the sender told, over ten times that it is a strike and twenty quick strikes turn the address away for ten seconds; a message that holds a link is not passed on; the data has a depth limit |
| Codes | Fifteen consonants so that they hold no word and do not look alike; a blocklist of three letter pieces. Ten wrong codes from one address in a minute turn it away for a minute |
| The secret of a place | 192 random bits from the operating system, compared in constant time, never in an address, never logged, kept in memory only |
| Names | A fixed list unless the owner allows free names, then 1 to 16 characters of a small set with no `http` or `www` |
| Scores | Origin, JSON only, 1 KB, a whole number, the rules of the game, a rate per address |
| The owner page and its interface | A key of 256 random bits in a file of mode 600, compared in constant time, sent as a bearer token, kept in memory by the page. Ten wrong keys in a minute turn the address away. A strict content security policy, no inline script |
| Files | The database and the key are created with mode 600 in a directory of mode 700. A backup is read back and counted. A restore checks the file first, keeps the old database and replaces it in one transaction of SQLite |

Out of scope: a flood from thousands of addresses can fill the table of rooms and the connections; the owner sees it on the page and sets the limits. The server does not read a text that was written to get around the link check. Anybody behind the same address shares its limits and its penalties.

## Choices

- **Rooms are actors.** One task owns a room and its order of messages. Sockets reach it through a queue with an end; a socket that does not read is dropped by the room and marked away, it never blocks the room.
- **Everything about a stranger is bounded before a room exists.** A message is taken from the bucket of its socket before it is parsed.
- **Scores wait for the disk.** The answer is sent after the commit with `synchronous=FULL`.
- **One order.** The room gives out `seq`, and `all` includes the sender.

## Deviations

See CONTRIBUTING.md.

## Done

- Two browsers in each of three engines join, play, lose a connection and come back, and see the scores.
- Each of the six worst faults of the idea has a test.
- `make check` passes.
