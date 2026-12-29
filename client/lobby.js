"use strict";
(() => {
    class LobbyError extends Error {
        type;
        status;
        constructor(type, message, status = 0, cause) {
            super(message, cause === undefined ? undefined : { cause });
            this.name = "LobbyError";
            this.type = type;
            this.status = status;
        }
    }
    const isRecord = (value) => typeof value === "object" && value !== null && !Array.isArray(value);
    const text = (value) => (typeof value === "string" ? value : undefined);
    const whole = (value) => typeof value === "number" && Number.isInteger(value) ? value : undefined;
    function parsePlayers(value) {
        if (!Array.isArray(value))
            return [];
        const players = [];
        for (const item of value) {
            if (!isRecord(item))
                continue;
            const id = whole(item["id"]);
            const name = text(item["name"]);
            if (id !== undefined && name !== undefined)
                players.push({ id, name, here: item["here"] === true });
        }
        return players;
    }
    const SEND_EVERY = 50;
    const MAX_WAITING = 500;
    const STALL = 2500;
    const REWIND_AFTER = 400;
    const LEAVE_WAIT = 5000;
    const here = document.currentScript;
    const state = { server: here instanceof HTMLScriptElement && here.src ? new URL(here.src).origin : "" };
    let rememberedName;
    function websocketUrl() {
        if (state.server === "")
            throw new LobbyError("server", "set lobby.server to the address of the server");
        const url = new URL("/v1/ws", state.server);
        url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
        return url.href;
    }
    async function request(method, path, body) {
        if (state.server === "")
            throw new LobbyError("server", "set lobby.server to the address of the server");
        const init = { method, headers: {}, cache: "no-store" };
        if (body !== undefined) {
            init.body = JSON.stringify(body);
            init.headers = { "content-type": "application/json" };
        }
        let response;
        try {
            response = await fetch(new URL(path, state.server), init);
        }
        catch (error) {
            throw new LobbyError("network", "the server cannot be reached", 0, { cause: error });
        }
        const answer = await response.json().catch(() => undefined);
        if (!response.ok) {
            const type = isRecord(answer) ? text(answer["code"]) : undefined;
            const title = isRecord(answer) ? text(answer["title"]) : undefined;
            throw new LobbyError(type ?? "http", title ?? `the server answered ${response.status}`, response.status);
        }
        if (!isRecord(answer))
            throw new LobbyError("answer", "the server sent something unexpected", response.status);
        return answer;
    }
    function open(first) {
        return new Promise((resolve, reject) => {
            const socket = new WebSocket(websocketUrl());
            const timer = setTimeout(() => {
                socket.close();
                reject(new LobbyError("timeout", "the server did not answer"));
            }, 10000);
            const fail = (error) => {
                clearTimeout(timer);
                reject(error);
            };
            let opened = false;
            socket.addEventListener("open", () => {
                opened = true;
                socket.send(JSON.stringify(first));
            });
            socket.addEventListener("close", () => fail(new LobbyError("closed", opened
                ? "the connection closed"
                : `the server did not accept the connection: is the origin of this page (${location.origin}) given to --origin?`)));
            socket.addEventListener("message", (event) => {
                const data = event.data;
                const message = typeof data === "string" ? JSON.parse(data) : undefined;
                if (!isRecord(message))
                    return;
                if (message["t"] === "error") {
                    fail(new LobbyError(text(message["type"]) ?? "error", text(message["message"]) ?? "refused"));
                    return;
                }
                if (message["t"] !== "joined")
                    return;
                const code = text(message["code"]);
                const you = whole(message["you"]);
                const name = text(message["name"]);
                const secret = text(message["secret"]);
                const host = whole(message["host"]);
                const hold = whole(message["hold"]);
                const sleep = whole(message["sleep"]);
                const lastN = whole(message["last_n"]);
                const max = whole(message["max"]);
                if (code === undefined || you === undefined || name === undefined || secret === undefined || host === undefined || hold === undefined || sleep === undefined || lastN === undefined || max === undefined) {
                    fail(new LobbyError("answer", "the server sent something unexpected"));
                    return;
                }
                clearTimeout(timer);
                resolve({ socket, code, you, name, secret, host, hold, sleep, lastN, max, players: parsePlayers(message["players"]) });
            });
        });
    }
    const keyFor = (game) => `lobbybox:${state.server}:${game}`;
    function remember(game, code, secret, queue) {
        try {
            sessionStorage.setItem(keyFor(game), JSON.stringify({ code, secret, queue }));
        }
        catch {
            try {
                sessionStorage.setItem(keyFor(game), JSON.stringify({ code, secret }));
            }
            catch {
                return;
            }
        }
    }
    function forget(game) {
        try {
            sessionStorage.removeItem(keyFor(game));
        }
        catch {
            return;
        }
    }
    const isTarget = (value) => value === "all" || value === "host" || (whole(value) !== undefined && Number(value) > 0 && Number(value) <= 0xffffffff);
    function parseWaiting(value) {
        if (!Array.isArray(value))
            return [];
        const queue = [];
        for (const item of value) {
            if (!Array.isArray(item))
                continue;
            const n = whole(item[0]);
            const to = item[1];
            const encoded = text(item[2]);
            if (n !== undefined && isTarget(to) && encoded !== undefined)
                queue.push([n, to, encoded]);
        }
        return queue;
    }
    function remembered(game) {
        try {
            const raw = sessionStorage.getItem(keyFor(game));
            const value = raw === null ? undefined : JSON.parse(raw);
            if (!isRecord(value))
                return undefined;
            const code = text(value["code"]);
            const secret = text(value["secret"]);
            return code === undefined || secret === undefined ? undefined : { code, secret, queue: parseWaiting(value["queue"]) };
        }
        catch {
            return undefined;
        }
    }
    class Room {
        code;
        you;
        name;
        host;
        players;
        lastSeq = 0;
        connected = true;
        game;
        secret;
        hold;
        sleep;
        maxBytes;
        socket;
        ended = false;
        leaving = false;
        lastSent = 0;
        nextN = 1;
        pacer;
        stall;
        rewinding;
        pending = [];
        inflight = [];
        saving = false;
        wake;
        listeners = {
            message: [],
            join: [],
            leave: [],
            away: [],
            back: [],
            host: [],
            reconnecting: [],
            reconnected: [],
            problem: [],
            refused: [],
            close: [],
        };
        constructor(game, joined, queue = []) {
            this.game = game;
            this.code = joined.code;
            this.you = joined.you;
            this.name = joined.name;
            this.host = joined.host;
            this.players = joined.players;
            this.secret = joined.secret;
            this.hold = joined.hold;
            this.sleep = joined.sleep;
            this.maxBytes = joined.max;
            this.nextN = joined.lastN + 1;
            this.socket = joined.socket;
            for (const [n, to, encoded] of queue) {
                if (n !== this.nextN)
                    continue;
                this.pending.push({ kind: "send", to, text: encoded, n });
                this.nextN += 1;
            }
            this.save();
            this.attach(joined.socket);
            addEventListener("pagehide", () => this.save());
            const nudge = () => this.wake?.();
            document.addEventListener("visibilitychange", () => {
                if (document.visibilityState === "visible")
                    nudge();
            });
            addEventListener("online", nudge);
            queueMicrotask(() => this.pump());
        }
        get isHost() {
            return this.host === this.you;
        }
        get waiting() {
            return this.pending.length + this.inflight.length;
        }
        on(event, listener) {
            this.listeners[event].push(listener);
            return () => this.off(event, listener);
        }
        off(event, listener) {
            const list = this.listeners[event];
            const index = list.indexOf(listener);
            if (index >= 0)
                list.splice(index, 1);
        }
        send(data, to = "all") {
            return this.enqueue("send", data, to);
        }
        state(data, to = "all") {
            return this.enqueue("state", data, to);
        }
        leave() {
            if (this.ended || this.leaving)
                return;
            this.leaving = true;
            if (this.waiting === 0) {
                this.finishLeave();
                return;
            }
            setTimeout(() => this.finishLeave(), LEAVE_WAIT);
        }
        save() {
            this.saving = false;
            if (this.ended)
                return;
            const queue = [];
            for (const entry of [...this.inflight, ...this.pending]) {
                if (entry.n !== undefined)
                    queue.push([entry.n, entry.to, entry.text]);
            }
            remember(this.game, this.code, this.secret, queue);
        }
        saveSoon() {
            if (this.saving)
                return;
            this.saving = true;
            queueMicrotask(() => this.save());
        }
        enqueue(kind, data, to) {
            if (this.ended || this.leaving)
                return false;
            if (!isTarget(to)) {
                this.emit("problem", "receiver", 'the receiver is "all", "host" or the number of a player');
                return false;
            }
            let encoded;
            try {
                encoded = JSON.stringify(data);
            }
            catch {
                encoded = undefined;
            }
            if (encoded === undefined) {
                this.emit("problem", "data", "the data cannot be sent as JSON");
                return false;
            }
            if (new TextEncoder().encode(encoded).length + 64 > this.maxBytes) {
                this.emit("problem", "too_big", `the message is longer than the ${this.maxBytes} bytes that the server takes`);
                return false;
            }
            if (kind === "state") {
                this.pending = this.pending.filter((entry) => !(entry.kind === "state" && entry.to === to));
            }
            if (this.waiting >= MAX_WAITING) {
                this.emit("problem", "queue", `more than ${MAX_WAITING} messages wait to be sent`);
                return false;
            }
            this.pending.push({ kind, to, text: encoded, n: kind === "send" ? this.nextN++ : undefined });
            if (kind === "send")
                this.saveSoon();
            this.pump();
            return true;
        }
        finishLeave() {
            if (this.ended)
                return;
            this.ended = true;
            this.connected = false;
            this.pending = [];
            this.inflight = [];
            for (const timer of [this.pacer, this.stall, this.rewinding])
                if (timer !== undefined)
                    clearTimeout(timer);
            forget(this.game);
            if (this.socket.readyState === WebSocket.OPEN)
                this.socket.send(JSON.stringify({ t: "leave" }));
            this.socket.close();
            this.emit("close", "left");
        }
        pump() {
            if (this.pacer !== undefined || this.ended)
                return;
            if (!this.connected || this.socket.readyState !== WebSocket.OPEN)
                return;
            const wait = this.lastSent + SEND_EVERY - Date.now();
            if (wait > 0) {
                this.pacer = setTimeout(() => {
                    this.pacer = undefined;
                    this.pump();
                }, wait);
                return;
            }
            const entry = this.pending.shift();
            if (entry === undefined)
                return;
            const number = entry.n === undefined ? "" : `"n":${entry.n},`;
            this.socket.send(`{"t":"send","to":${JSON.stringify(entry.to)},${number}"data":${entry.text}}`);
            this.lastSent = Date.now();
            if (entry.kind === "send") {
                this.inflight.push(entry);
                this.watch();
            }
            this.pump();
        }
        watch() {
            if (this.stall !== undefined)
                clearTimeout(this.stall);
            this.stall = setTimeout(() => {
                this.stall = undefined;
                if (this.inflight.length > 0)
                    this.rewind();
            }, STALL);
        }
        rewind() {
            this.pending = [...this.inflight, ...this.pending];
            this.inflight = [];
            this.pump();
        }
        acknowledge(n) {
            this.inflight = this.inflight.filter((entry) => entry.n === undefined || entry.n > n);
            this.pending = this.pending.filter((entry) => entry.n === undefined || entry.n > n);
            this.saveSoon();
            if (this.inflight.length === 0 && this.stall !== undefined) {
                clearTimeout(this.stall);
                this.stall = undefined;
            }
            else if (this.inflight.length > 0) {
                this.watch();
            }
            if (this.leaving && this.waiting === 0)
                this.finishLeave();
        }
        emit(event, ...args) {
            for (const listener of [...this.listeners[event]])
                listener(...args);
        }
        person(id) {
            return this.players.find((player) => player.id === id);
        }
        attach(socket) {
            socket.addEventListener("message", (event) => {
                if (socket !== this.socket)
                    return;
                const data = event.data;
                let message;
                try {
                    message = typeof data === "string" ? JSON.parse(data) : undefined;
                }
                catch {
                    return;
                }
                if (isRecord(message))
                    this.handle(message);
            });
            socket.addEventListener("close", () => {
                if (socket !== this.socket || this.ended)
                    return;
                void this.reconnect();
            });
        }
        handle(message) {
            const id = whole(message["id"]);
            switch (message["t"]) {
                case "msg": {
                    const from = whole(message["from"]);
                    const seq = whole(message["seq"]);
                    if (from !== undefined && seq !== undefined) {
                        this.lastSeq = seq;
                        this.emit("message", from, message["data"], { seq, to: text(message["to"]) ?? "all" });
                    }
                    break;
                }
                case "ack": {
                    const n = whole(message["n"]);
                    if (n !== undefined)
                        this.acknowledge(n);
                    break;
                }
                case "refused": {
                    const n = whole(message["n"]);
                    if (n === undefined)
                        break;
                    const gone = [...this.inflight, ...this.pending].find((entry) => entry.n === n);
                    this.inflight = this.inflight.filter((entry) => entry.n !== n);
                    this.pending = this.pending.filter((entry) => entry.n !== n);
                    this.saveSoon();
                    const type = text(message["type"]) ?? "refused";
                    const reason = text(message["message"]) ?? "";
                    if (gone !== undefined) {
                        const data = JSON.parse(gone.text);
                        this.emit("refused", data, type, reason);
                    }
                    this.emit("problem", type, reason);
                    if (this.inflight.length === 0 && this.stall !== undefined) {
                        clearTimeout(this.stall);
                        this.stall = undefined;
                    }
                    if (this.leaving && this.waiting === 0)
                        this.finishLeave();
                    break;
                }
                case "replaced": {
                    if (this.ended)
                        break;
                    this.ended = true;
                    this.connected = false;
                    this.pending = [];
                    this.inflight = [];
                    for (const timer of [this.pacer, this.stall, this.rewinding])
                        if (timer !== undefined)
                            clearTimeout(timer);
                    forget(this.game);
                    this.emit("close", "elsewhere");
                    break;
                }
                case "join": {
                    const name = text(message["name"]);
                    if (id !== undefined && name !== undefined) {
                        const player = { id, name, here: true };
                        this.players = [...this.players.filter((other) => other.id !== id), player];
                        this.emit("join", player);
                    }
                    break;
                }
                case "away": {
                    const player = id === undefined ? undefined : this.person(id);
                    if (player) {
                        player.here = false;
                        this.emit("away", player);
                    }
                    break;
                }
                case "back": {
                    const player = id === undefined ? undefined : this.person(id);
                    if (player) {
                        player.here = true;
                        this.emit("back", player);
                    }
                    break;
                }
                case "left": {
                    const player = id === undefined ? undefined : this.person(id);
                    if (player) {
                        this.players = this.players.filter((other) => other !== player);
                        this.emit("leave", player);
                    }
                    break;
                }
                case "host":
                    if (id !== undefined) {
                        this.host = id;
                        this.emit("host", id);
                    }
                    break;
                case "error": {
                    const type = text(message["type"]) ?? "error";
                    this.emit("problem", type, text(message["message"]) ?? "");
                    if ((type === "busy" || type === "rate" || type === "again") && this.rewinding === undefined) {
                        this.rewinding = setTimeout(() => {
                            this.rewinding = undefined;
                            if (this.inflight.length > 0)
                                this.rewind();
                        }, REWIND_AFTER);
                    }
                    break;
                }
                default:
                    break;
            }
        }
        pause(milliseconds) {
            return new Promise((resolve) => {
                const done = () => {
                    clearTimeout(timer);
                    this.wake = undefined;
                    resolve();
                };
                const timer = setTimeout(done, milliseconds);
                this.wake = done;
            });
        }
        async reconnect() {
            this.connected = false;
            this.emit("reconnecting");
            const deadline = Date.now() + Math.max(this.hold, this.sleep) * 1000;
            let wait = 250;
            while (!this.ended && Date.now() < deadline) {
                try {
                    const joined = await open({ t: "back", game: this.game, code: this.code, secret: this.secret });
                    if (this.ended) {
                        joined.socket.close();
                        return;
                    }
                    this.socket = joined.socket;
                    this.you = joined.you;
                    this.host = joined.host;
                    this.players = joined.players;
                    this.nextN = Math.max(this.nextN, joined.lastN + 1);
                    this.connected = true;
                    this.attach(joined.socket);
                    this.emit("reconnected");
                    this.rewind();
                    return;
                }
                catch (error) {
                    if (error instanceof LobbyError && error.type === "no_room")
                        break;
                    await this.pause(wait);
                    wait = Math.min(wait * 2, 4000);
                }
            }
            if (!this.ended) {
                this.ended = true;
                this.pending = [];
                this.inflight = [];
                forget(this.game);
                this.emit("close", "gone");
            }
        }
    }
    async function join(game, options = {}) {
        const earlier = remembered(game);
        if (earlier !== undefined && options.code !== undefined && earlier.code.toUpperCase() === options.code.toUpperCase()) {
            const back = await resume(game);
            if (back !== null)
                return back;
        }
        const first = { t: "join", game };
        if (options.name !== undefined)
            first["name"] = options.name;
        if (options.code !== undefined)
            first["code"] = options.code;
        if (options.public !== undefined)
            first["public"] = options.public;
        const joined = await open(first);
        rememberedName = joined.name;
        return new Room(game, joined);
    }
    async function resume(game) {
        const earlier = remembered(game);
        if (earlier === undefined)
            return null;
        try {
            const joined = await open({ t: "back", game, code: earlier.code, secret: earlier.secret });
            rememberedName = joined.name;
            return new Room(game, joined, earlier.queue);
        }
        catch (error) {
            if (error instanceof LobbyError && (error.type === "no_room" || error.type === "no_game")) {
                forget(game);
                return null;
            }
            throw error;
        }
    }
    function query(parameters) {
        const search = new URLSearchParams();
        for (const [key, value] of Object.entries(parameters)) {
            if (value !== undefined)
                search.set(key, String(value));
        }
        const result = search.toString();
        return result === "" ? "" : `?${result}`;
    }
    function nextOf(answer) {
        return text(answer["next"]) ?? null;
    }
    async function rooms(game, options = {}) {
        const answer = await request("GET", `/v1/games/${encodeURIComponent(game)}/rooms${query(options)}`);
        const list = Array.isArray(answer["rooms"]) ? answer["rooms"] : [];
        const found = [];
        for (const item of list) {
            if (!isRecord(item))
                continue;
            const code = text(item["code"]);
            const players = whole(item["players"]);
            const max = whole(item["max"]);
            if (code !== undefined && players !== undefined && max !== undefined)
                found.push({ code, players, max });
        }
        return { rooms: found, next: nextOf(answer) };
    }
    async function name() {
        if (rememberedName !== undefined)
            return rememberedName;
        const answer = await request("GET", "/v1/name");
        const assigned = text(answer["name"]);
        if (assigned === undefined)
            throw new LobbyError("answer", "the server sent something unexpected");
        rememberedName = assigned;
        return assigned;
    }
    async function score(game, value, options = {}) {
        const who = options.name ?? (await name());
        const answer = await request("POST", `/v1/games/${encodeURIComponent(game)}/scores`, { name: who, value });
        const rank = whole(answer["rank"]);
        if (rank === undefined)
            throw new LobbyError("answer", "the server sent something unexpected");
        return { rank };
    }
    async function top(game, options = {}) {
        const answer = await request("GET", `/v1/games/${encodeURIComponent(game)}/top${query(options)}`);
        const list = Array.isArray(answer["scores"]) ? answer["scores"] : [];
        const scores = [];
        for (const item of list) {
            if (!isRecord(item))
                continue;
            const who = text(item["name"]);
            const value = whole(item["value"]);
            const at = text(item["at"]);
            if (who !== undefined && value !== undefined && at !== undefined)
                scores.push({ name: who, value, at });
        }
        return { scores, next: nextOf(answer) };
    }
    const api = {
        get server() {
            return state.server;
        },
        set server(address) {
            state.server = address === "" ? "" : new URL(address).origin;
        },
        join,
        resume,
        rooms,
        score,
        top,
        name,
        LobbyError,
    };
    Object.defineProperty(globalThis, "lobby", { value: api, enumerable: true, configurable: true });
})();
