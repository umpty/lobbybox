"use strict";
(() => {
  const $ = (id) => {
    const element = document.getElementById(id);
    if (!element) throw new Error(`missing ${id}`);
    return element;
  };
  const field = (id) => {
    const element = $(id);
    if (!(element instanceof HTMLInputElement || element instanceof HTMLSelectElement)) throw new Error(`not a field ${id}`);
    return element;
  };
  class ApiError extends Error {
    constructor(message, status) {
      super(message);
      this.status = status;
    }
  }
  let key = "";
  let timer = 0;
  let cursor = null;
  let loadingScores = false;

  const gate = $("gate");
  const gateError = $("gate-error");
  const app = $("app");
  const tabs = $("tabs");
  const lock = $("lock");

  function el(tag, text, className) {
    const element = document.createElement(tag);
    if (text !== undefined) element.textContent = text;
    if (className) element.className = className;
    return element;
  }

  async function call(method, path) {
    let response;
    try {
      response = await fetch(path, { method, headers: { authorization: `Bearer ${key}` }, cache: "no-store" });
    } catch {
      throw new ApiError("The server cannot be reached", 0);
    }
    if (response.status === 204) return null;
    const body = await response.json().catch(() => null);
    if (!response.ok) {
      throw new ApiError(body && body.title ? body.title : `Answer ${response.status}`, response.status);
    }
    return body;
  }

  function age(seconds) {
    if (seconds < 90) return `${seconds} s`;
    if (seconds < 5400) return `${Math.round(seconds / 60)} min`;
    return `${Math.round(seconds / 3600)} h`;
  }

  function figures(status) {
    const items = [
      ["Rooms open", status.rooms_open],
      ["Players here", status.players_here],
      ["Sockets now", status.sockets],
      ["Scores stored", status.scores_stored === null ? "n/a" : status.scores_stored],
      ["Refused", status.since_start.refused],
      ["Uptime", age(status.uptime)],
    ];
    const list = $("figures");
    list.removeAttribute("data-stale");
    list.replaceChildren(
      ...items.map(([label, value]) => {
        const group = el("div");
        group.append(el("dt", label), el("dd", String(value)));
        return group;
      }),
    );
    const storage = $("storage");
    storage.hidden = !status.storage_failing_since;
    storage.textContent = status.storage_failing_since ? `The database cannot be written since ${status.storage_failing_since.replace("T", " ").replace("Z", "")}` : "";
  }

  function skeleton(body, columns) {
    body.replaceChildren(
      ...[0, 1, 2].map(() => {
        const row = el("tr", undefined, "skeleton");
        for (let index = 0; index < columns; index += 1) {
          const cell = el("td");
          cell.append(el("span"));
          row.append(cell);
        }
        return row;
      }),
    );
  }

  function failure(error, stateElement) {
    if (error.status === 401 || error.status === 429) {
      signOut(error.message);
      return;
    }
    stateElement.textContent = `${error.message}`;
    stateElement.className = "state problem";
    $("figures").setAttribute("data-stale", "1");
  }

  async function refreshRooms(first) {
    const body = $("rooms-body");
    const state = $("rooms-state");
    if (first) skeleton(body, 6);
    try {
      const status = await call("GET", "/admin/api/status");
      figures(status);
      const rows = status.rooms.map((room) => {
        const row = el("tr");
        row.append(
          el("td", room.code, "code"),
          el("td", room.game, "wide"),
          el("td", `${room.players}/${room.max}`, "num"),
          el("td", String(room.here), "num"),
          el("td", String(room.messages), "num wide"),
          el("td", age(room.age), "num wide"),
        );
        return row;
      });
      body.replaceChildren(...rows);
      state.className = "state";
      state.textContent = rows.length === 0 ? "No rooms" : status.rooms_open > rows.length ? `Showing ${rows.length} of ${status.rooms_open}` : "";
      const select = field("game");
      if (select instanceof HTMLSelectElement && select.options.length === 1) {
        for (const game of status.games) select.append(new Option(game, game));
        const wanted = new URLSearchParams(location.hash.split("?")[1] || "").get("game");
        if (wanted && status.games.includes(wanted)) select.value = wanted;
      }
    } catch (error) {
      body.replaceChildren();
      failure(error, state);
    }
  }

  function scoreRow(score) {
    const row = el("tr");
    const remove = el("button", "Remove", "danger");
    remove.type = "button";
    remove.setAttribute("aria-label", `Remove ${score.name}, ${score.value}`);
    let armedAt = 0;
    remove.addEventListener("click", async () => {
      if (!remove.dataset.sure) {
        remove.dataset.sure = "1";
        remove.textContent = "Sure?";
        remove.setAttribute("aria-label", `Sure? Remove ${score.name}, ${score.value}`);
        armedAt = Date.now();
        setTimeout(() => {
          delete remove.dataset.sure;
          remove.textContent = "Remove";
          remove.setAttribute("aria-label", `Remove ${score.name}, ${score.value}`);
        }, 4000);
        return;
      }
      if (Date.now() - armedAt < 600) return;
      remove.disabled = true;
      try {
        await call("DELETE", `/admin/api/scores/${score.id}`);
        const next = row.nextElementSibling || row.previousElementSibling;
        row.remove();
        const target = next ? next.querySelector("button") : null;
        if (target) target.focus();
        else $("scores-panel").focus();
        if (!$("scores-body").children.length) $("scores-state").textContent = "No scores";
        figures(await call("GET", "/admin/api/status"));
      } catch (error) {
        remove.disabled = false;
        failure(error, $("scores-state"));
      }
    });
    const last = el("td");
    last.append(remove);
    row.append(
      el("td", score.name),
      el("td", score.game, "wide"),
      el("td", String(score.value), "num"),
      el("td", score.at.replace("T", " ").replace("Z", ""), "wide"),
      last,
    );
    return row;
  }

  async function loadScores(more) {
    if (loadingScores) return;
    loadingScores = true;
    const body = $("scores-body");
    const state = $("scores-state");
    if (!more) {
      cursor = null;
      skeleton(body, 5);
    }
    const parameters = new URLSearchParams({ limit: "50" });
    const game = field("game").value;
    if (game) parameters.set("game", game);
    if (more && cursor !== null) parameters.set("before", String(cursor));
    try {
      const answer = await call("GET", `/admin/api/scores?${parameters}`);
      if (!more) body.replaceChildren();
      body.append(...answer.scores.map(scoreRow));
      cursor = answer.next;
      $("more").hidden = answer.next === null;
      state.className = "state";
      state.textContent = body.children.length === 0 ? "No scores" : "";
    } catch (error) {
      if (!more) body.replaceChildren();
      failure(error, state);
    } finally {
      loadingScores = false;
    }
  }

  function show() {
    const scores = location.hash.startsWith("#scores");
    $("rooms").hidden = scores;
    $("scores").hidden = !scores;
    for (const [id, on] of [["tab-rooms", !scores], ["tab-scores", scores]]) {
      if (on) $(id).setAttribute("aria-current", "page");
      else $(id).removeAttribute("aria-current");
    }
    if (key === "") return;
    if (scores) void loadScores(false);
    else void refreshRooms(true);
  }

  function signOut(message) {
    key = "";
    clearInterval(timer);
    app.hidden = true;
    tabs.hidden = true;
    lock.hidden = true;
    gate.hidden = false;
    field("key").value = "";
    gateError.hidden = !message;
    gateError.textContent = message || "";
    $("key").setAttribute("aria-invalid", message ? "true" : "false");
    $("key").focus();
  }

  gate.addEventListener("submit", async (event) => {
    event.preventDefault();
    key = field("key").value.trim();
    try {
      await call("GET", "/admin/api/status");
    } catch (error) {
      signOut(error.status === 401 ? "Wrong key" : error.message);
      return;
    }
    field("key").value = "";
    gate.hidden = true;
    gateError.hidden = true;
    app.hidden = false;
    tabs.hidden = false;
    lock.hidden = false;
    if (!location.hash) location.hash = "#rooms";
    show();
    $("tab-rooms").focus();
    timer = setInterval(() => {
      if (document.visibilityState === "visible" && !location.hash.startsWith("#scores")) void refreshRooms(false);
    }, 5000);
  });
  field("key").focus();
  lock.addEventListener("click", () => signOut(""));
  window.addEventListener("hashchange", show);
  field("game").addEventListener("change", () => void loadScores(false));
  $("more").addEventListener("click", () => void loadScores(true));
})();
