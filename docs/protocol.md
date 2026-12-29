# Messages on the socket

Connect to `/v1/ws` with an `Origin` that the server allows. Every message is one text frame of JSON, at most 16 KB (the first one at most 1 KB). The first message must arrive within 5 seconds.

## From the player

| Message | Meaning |
|---|---|
| `{"t":"join","game":"snake"}` | Make a room. Add `"public":true` to list it, `"name":"..."` to ask for a name. |
| `{"t":"join","game":"snake","code":"KXTR"}` | Join a room. |
| `{"t":"back","game":"snake","code":"KXTR","secret":"..."}` | Come back to a place with the secret that `joined` gave. |
| `{"t":"send","to":"all","n":7,"data":{...}}` | Send `data`, any JSON. `to` is `"all"` (the default, the sender too), `"host"` or the number of a player. `n` is optional: a counter that starts at 1 and goes up by one for each message of the player. A message with `n` is passed on once, in order, and confirmed with `ack`; a message without `n` is passed on as it comes and not confirmed. |
| `{"t":"leave"}` | Leave at once. |

Unknown fields are refused.

## From the server

| Message | Meaning |
|---|---|
| `{"t":"joined","code","game","you","name","secret","host","public","hold","sleep","last_n","max","back","players":[{"id","name","here"}]}` | The first answer, also after `back`. The library keeps `secret` in the session storage of the tab. `last_n` is the last number that the server took from the player, `max` the longest message in bytes and `sleep` the seconds that a room with nobody present is kept. |
| `{"t":"msg","seq","from","to","data"}` | A message. `seq` is given out by the room, so it is the same for everybody. |
| `{"t":"join","id","name"}`, `{"t":"away","id"}`, `{"t":"back","id"}`, `{"t":"left","id"}` | A player came, lost the connection, came back or is gone. |
| `{"t":"host","id"}` | The host role moved. A host who comes back after the role moved on during the absence gets it back. |
| `{"t":"refused","n","type","message"}` | The message with that number was refused for good (a link, data that is not valid, a receiver who is not there). The number is used up: the next message goes on. |
| `{"t":"replaced"}` | Another connection took the place of this one. The connection is closed and the library does not come back. |
| `{"t":"ack","n"}` | The message with that number and every one before it was passed on. A number that was seen before is confirmed again and not passed on twice. A number that skips one is refused with the error `again`. |
| `{"t":"error","type","message"}` | A refusal, see [errors.md](errors.md). A socket is closed after a refusal of `join` or `back`, after too many mistakes and when it sends too much. |

The server sends a ping every 5 seconds. A connection that has been silent for 15 seconds counts as lost. A socket that sends more than 30 messages or 32 KB a second has the surplus dropped, with an error `rate` each time; one that sends ten times that is closed and its address is turned away for ten seconds.

## Order

Within a room the order of `msg` is the order of `seq`. Between rooms there is none.
