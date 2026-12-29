# Errors

Every refusal of the HTTP interface is a problem document (RFC 9457) with the fields `type`, `title`, `status` and `code`. Branch on `code`. A refusal on a socket is a message `{"t":"error","type":"<code>","message":"..."}` and, where it says so, the socket is closed.

| Code | Where | Meaning |
|---|---|---|
| `origin` | HTTP, socket | The `Origin` header is missing or not one of the allowed origins. |
| `rate` | HTTP, socket | Too many requests or messages. HTTP answers 429 with `Retry-After`. |
| `key` | HTTP | The key of the owner is missing or wrong. |
| `no_game` | HTTP, socket | The game is not served here. |
| `no_room` | socket | No such room, or the secret does not fit. Both look the same on purpose. |
| `room_full` | socket | The room has all its places taken. |
| `name_invalid` | socket | The name is not allowed. |
| `name_taken` | socket | Another player in the room has that name. |
| `link` | socket | The message holds a link and links are not passed on. |
| `too_big` | HTTP, socket | The first message or the request is too large. |
| `bad_message` | socket | The message is not one the server knows. |
| `too_fast` | socket | The address joined too often or failed too often. Wait. |
| `busy` | HTTP, socket | The server or the room cannot take more now. Try again. |
| `no_player` | socket | Nobody present to receive the message. |
| `not_found` | HTTP | No such address. |
| `score_low` | HTTP | The score is below what the game allows. |
| `score_high` | HTTP | The score is above what the game allows. |
| `score_rate` | HTTP | Too many scores from this name in a minute. |
| `score_repeat` | HTTP | The same score from this name a moment ago. |
