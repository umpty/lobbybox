"use strict";
(() => {
  const GAME = "taprace";
  const SECONDS = Number(new URLSearchParams(location.search).get("seconds")) || 10;
  const $ = (id) => document.getElementById(id);
  let room = null;
  let taps = 0;
  let running = false;
  const counts = new Map();

  function text(tag, value) {
    const element = document.createElement(tag);
    element.textContent = value;
    return element;
  }

  function problem(message) {
    $("problem").hidden = !message;
    $("problem").textContent = message || "";
  }

  function drawPlayers() {
    $("players").replaceChildren(
      ...room.players.map((player) => {
        const item = document.createElement("li");
        if (!player.here) item.dataset.away = "1";
        const name = player.id === room.you ? `${player.name} (you)` : player.name;
        item.append(text("span", player.id === room.host ? `${name}, host` : name), text("b", String(counts.get(player.id) || 0)));
        return item;
      }),
    );
    $("begin").hidden = !room.isHost || running;
  }

  async function drawTop() {
    const answer = await lobby.top(GAME, { days: 7, limit: 5 });
    $("top").replaceChildren(
      ...answer.scores.map((entry) => {
        const item = document.createElement("li");
        item.append(text("span", entry.name), text("b", String(entry.value)));
        return item;
      }),
    );
  }

  function finish() {
    running = false;
    $("tap").disabled = true;
    $("clock").textContent = `${taps} taps`;
    lobby
      .score(GAME, taps)
      .then(drawTop)
      .catch((error) => {
        $("clock").textContent = error.message;
      });
    drawPlayers();
  }

  function begin() {
    taps = 0;
    counts.clear();
    running = true;
    $("tap").disabled = false;
    drawPlayers();
    const end = Date.now() + SECONDS * 1000;
    const tick = () => {
      const left = Math.max(0, end - Date.now());
      $("clock").textContent = `${(left / 1000).toFixed(1)} s`;
      if (left > 0) setTimeout(tick, 100);
      else finish();
    };
    tick();
  }

  function wire() {
    window.room = room;
    $("start").hidden = true;
    $("room").hidden = false;
    $("room-code").textContent = room.code;
    room.on("message", (from, data) => {
      if (data && data.k === "start") begin();
      if (data && data.k === "taps") {
        counts.set(from, data.n);
        drawPlayers();
      }
    });
    for (const event of ["join", "leave", "away", "back", "host", "reconnected"]) room.on(event, drawPlayers);
    room.on("close", (reason) => {
      $("room").hidden = true;
      $("start").hidden = false;
      problem(reason === "gone" ? "The room is gone" : reason === "elsewhere" ? "Opened in another tab" : "");
    });
    drawPlayers();
  }

  async function enter(options) {
    problem("");
    try {
      room = await lobby.join(GAME, options);
      wire();
    } catch (error) {
      problem(error.message);
    }
  }

  $("create").addEventListener("click", () => enter({}));
  $("join-form").addEventListener("submit", (event) => {
    event.preventDefault();
    void enter({ code: $("code").value });
  });
  $("begin").addEventListener("click", () => room.send({ k: "start" }));
  $("tap").addEventListener("click", () => {
    if (!running) return;
    taps += 1;
    room.state({ k: "taps", n: taps });
  });
  drawTop().catch(() => {});
  lobby
    .resume(GAME)
    .then((back) => {
      if (back === null) return;
      room = back;
      wire();
    })
    .catch(() => {});
})();
