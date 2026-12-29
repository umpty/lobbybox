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
                if (code === undefined || you === undefined || name === undefined || secret === undefined || host === undefined || hold === undefined) {
                    fail(new LobbyError("answer", "the server sent something unexpected"));
                    return;
                }
                clearTimeout(timer);
                resolve({ socket, code, you, name, secret, host, hold, players: parsePlayers(message["players"]) });
            });
        });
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
        socket;
        ended = false;
        lastSent = 0;
        pacer;
        queue = [];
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
            close: [],
        };
        constructor(game, joined) {
            this.game = game;
            this.code = joined.code;
            this.you = joined.you;
            this.name = joined.name;
            this.host = joined.host;
            this.players = joined.players;
            this.secret = joined.secret;
            this.hold = joined.hold;
            this.socket = joined.socket;
            this.attach(joined.socket);
            const nudge = () => this.wake?.();
            document.addEventListener("visibilitychange", () => {
                if (document.visibilityState === "visible")
                    nudge();
            });
            addEventListener("online", nudge);
        }
        get isHost() {
            return this.host === this.you;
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
        send(data, to = "all", options = {}) {
            if (!this.connected || this.socket.readyState !== WebSocket.OPEN)
                return false;
            const key = options.every === true ? undefined : String(to);
            const waiting = key === undefined ? undefined : this.queue.find((entry) => entry.key === key);
            if (waiting) {
                waiting.data = data;
            }
            else {
                if (this.queue.length >= 200)
                    this.queue.shift();
                this.queue.push({ key, to, data });
            }
            this.flush();
            return true;
        }
        leave() {
            if (this.ended)
                return;
            this.ended = true;
            this.connected = false;
            this.queue = [];
            if (this.pacer !== undefined)
                clearTimeout(this.pacer);
            if (this.socket.readyState === WebSocket.OPEN)
                this.socket.send(JSON.stringify({ t: "leave" }));
            this.socket.close();
            this.emit("close", "left");
        }
        flush() {
            if (this.pacer !== undefined)
                return;
            const wait = this.lastSent + SEND_EVERY - Date.now();
            if (wait > 0) {
                this.pacer = setTimeout(() => {
                    this.pacer = undefined;
                    this.flush();
                }, wait);
                return;
            }
            const entry = this.queue.shift();
            if (entry === undefined)
                return;
            if (this.connected && this.socket.readyState === WebSocket.OPEN) {
                this.socket.send(JSON.stringify({ t: "send", to: entry.to, data: entry.data }));
                this.lastSent = Date.now();
            }
            if (this.queue.length > 0)
                this.flush();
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
                case "error":
                    this.emit("problem", text(message["type"]) ?? "error", text(message["message"]) ?? "");
                    break;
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
            this.queue = [];
            this.emit("reconnecting");
            const deadline = Date.now() + this.hold * 1000;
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
                    this.connected = true;
                    this.attach(joined.socket);
                    this.emit("reconnected");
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
                this.emit("close", "gone");
            }
        }
    }
    async function join(game, options = {}) {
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
        rooms,
        score,
        top,
        name,
        LobbyError,
    };
    Object.defineProperty(globalThis, "lobby", { value: api, enumerable: true, configurable: true });
})();
