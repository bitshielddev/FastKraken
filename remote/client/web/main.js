import load, { start } from "./pkg/fk_remote_client.js";
import { createNotices } from "./notices.js";
import { createStats } from "./stats.js";
import { listenToKeyboard, listenToPointer } from "./input.js";
import { listenToTouch } from "./touch.js";

const TOKEN_KEY = "fk-remote-token";
const ZOOM_KEY = "fk-remote-zoom";
const LEAST_WIDTH = 860;
const LEAST_HEIGHT = 520;
const LEAST_FIT = 1 / 1.6;
const MOST_FIT = 2.5;
const ZOOM_STEP = 1.15;
const RETRY_DELAYS = [500, 1000, 2000, 4000, 5000];
const REBUILDS_PER_MINUTE = 3;
const LONGEST_SILENCE = 4000;
const LONGEST_ANSWER = 4000;
const LONGEST_GREETING = 10000;
const CURSOR = /^[a-z-]{1,20}$/;

const options = new URLSearchParams(location.search);
const token = options.get("token") ?? sessionStorage.getItem(TOKEN_KEY) ?? history.state?.token ?? "";
const stage = document.getElementById("stage");
const notices = createNotices();
const stats = createStats(options.get("stats") === "1");
const agent = navigator.userAgentData?.platform ?? navigator.platform;

const page = {
  options,
  stage,
  stats,
  notices,
  mac: /mac/i.test(agent),
  touch: matchMedia("(pointer: coarse)").matches || options.get("touch") === "1",
  view: { width: 0, height: 0, scale: 1, fit: 1, cssWidth: 0, cssHeight: 0, deviceWidth: 0, deviceHeight: 0 },
  observers: new Set(),
  get canvas() {
    return canvas;
  },
  input,
  zoom,
  shot,
  post,
  cursor: "default",
};

let canvas = document.getElementById("screen");
let client = null;
let socket = null;
let greeted = false;
let farewell = null;
let attempts = 0;
let unanswered = 0;
let testing = false;
let retry = 0;
let seq = 0;
let frameRequest = 0;
let shots = [];
let framesDrawn = 0;
let rebuilds = [];
let rebuilding = false;
let zoomSteps = page.touch ? Number.parseInt(localStorage.getItem(ZOOM_KEY) ?? "0", 10) || 0 : 0;

function send(message) {
  if (!socket || socket.readyState !== WebSocket.OPEN) return false;
  socket.send(JSON.stringify(message));
  return true;
}

function input(message) {
  if (!greeted) return;
  seq += 1;
  const { type, ...rest } = message;
  if (!send({ type, seq, ...rest })) return;
  stats.sent(seq);
  unanswered ||= performance.now();
}

function fitFor(steps, least) {
  return Math.min(Math.max(least * ZOOM_STEP ** steps, LEAST_FIT), Math.max(MOST_FIT, least));
}

function deviceLength(length, exact) {
  const expected = length * devicePixelRatio;
  return Math.abs(exact - expected) < 2 ? exact : Math.round(expected);
}

function measure(entry) {
  const box = stage.getBoundingClientRect();
  if (box.width < 1 || box.height < 1) return;
  const ratio = devicePixelRatio;
  const exact = entry?.devicePixelContentBoxSize?.[0];
  const deviceWidth = deviceLength(box.width, exact?.inlineSize);
  const deviceHeight = deviceLength(box.height, exact?.blockSize);
  const least = Math.max(1, LEAST_WIDTH / box.width, LEAST_HEIGHT / box.height);
  const fit = fitFor(zoomSteps, least);
  const scale = ratio / fit;
  const old = page.view;
  page.view = {
    width: deviceWidth / scale,
    height: deviceHeight / scale,
    scale,
    fit,
    least,
    cssWidth: box.width,
    cssHeight: box.height,
    deviceWidth,
    deviceHeight,
  };
  if (old.scale === scale && old.deviceWidth === deviceWidth && old.deviceHeight === deviceHeight) return;
  client?.resize(deviceWidth, deviceHeight);
  if (greeted) send({ type: "resize", width: page.view.width, height: page.view.height, scale });
  tell("view", page.view);
}

function watchScale() {
  const same = matchMedia(`(resolution: ${devicePixelRatio}dppx)`);
  same.addEventListener(
    "change",
    () => {
      measure();
      watchScale();
    },
    { once: true },
  );
}

function zoom(change) {
  const { least, fit } = page.view;
  if (change !== 0 && Math.abs(fitFor(zoomSteps + change, least) - fit) > 1e-6) {
    zoomSteps += change;
    localStorage.setItem(ZOOM_KEY, String(zoomSteps));
    measure({ devicePixelContentBoxSize: [{ inlineSize: page.view.deviceWidth, blockSize: page.view.deviceHeight }] });
  }
  return {
    smaller: Math.abs(fitFor(zoomSteps + 1, least) - page.view.fit) > 1e-6,
    larger: Math.abs(fitFor(zoomSteps - 1, least) - page.view.fit) > 1e-6,
  };
}

function tell(kind, detail) {
  for (const observer of page.observers) observer(kind, detail);
}

function wake() {
  if (!frameRequest) frameRequest = requestAnimationFrame(tick);
}

function tick() {
  frameRequest = 0;
  if (!client) return;
  const began = performance.now();
  let frame;
  try {
    frame = client.draw();
  } catch (error) {
    fail(error);
    return;
  }
  if (client.lost()) {
    rebuild();
    return;
  }
  if (frame !== undefined) {
    send({ type: "ack", frame });
    const totals = client.totals();
    stats.drawn(totals, performance.now() - began);
    if (totals.stale === stats.stale) {
      framesDrawn += 1;
      notices.clear();
      if (framesDrawn === 1) afterFirstFrame();
    }
    stats.stale = totals.stale;
    totals.free();
  }
  if (client.has_pending()) {
    wake();
  } else if (shots.length > 0 && framesDrawn > 0) {
    if (frame === undefined) client.redraw();
    for (const done of shots.splice(0)) canvas.toBlob(done, "image/png");
  }
}

async function shot() {
  const picture = new Promise((done) => shots.push(done));
  wake();
  return post("shot", await picture);
}

async function post(kind, body) {
  const response = await fetch(`/debug/${kind}?token=${encodeURIComponent(token)}`, { method: "POST", body });
  return response.ok;
}

async function afterFirstFrame() {
  if (options.get("shot") === "1") {
    const wait = Number(options.get("shot_after") ?? 0);
    if (wait > 0) await new Promise((done) => setTimeout(done, wait));
    await shot();
  }
  const name = options.get("selftest");
  if (name) {
    const { run } = await import("./selftest.js");
    await run(page, name);
  }
}

function agrees(hello) {
  const [quad, shadow, underline, mono, poly, path_curve, path_paint] = client.sizes();
  const own = { quad, shadow, underline, mono, poly, path_curve, path_paint };
  return (
    hello.protocol === client.protocol() &&
    hello.gpui === client.gpui() &&
    Object.entries(own).every(([name, size]) => hello.sizes?.[name] === size)
  );
}

function receive(message) {
  tell("message", message);
  switch (message.type) {
    case "hello":
      if (!agrees(message)) {
        farewell = "This page and the app do not belong to the same version.";
        socket.close();
        return;
      }
      greeted = true;
      attempts = 0;
      break;
    case "cursor":
      page.cursor = CURSOR.test(message.style) ? message.style : "default";
      canvas.style.cursor = page.cursor;
      break;
    case "title":
      document.title = String(message.text);
      break;
    case "clipboard":
      notices.copy(String(message.text));
      break;
    case "open_url":
      notices.open(message.url);
      break;
    case "bye":
      farewell = String(message.reason);
      break;
  }
}

function connect() {
  clearTimeout(retry);
  if (socket || !client) return;
  farewell = null;
  const address = new URL("/ws", location.href);
  address.protocol = location.protocol === "https:" ? "wss:" : "ws:";
  address.search = new URLSearchParams({ token }).toString();
  const opening = new WebSocket(address);
  let opened = false;
  socket = opening;
  opening.binaryType = "arraybuffer";
  setTimeout(() => {
    if (socket === opening && !greeted) lose(false);
  }, LONGEST_GREETING);
  opening.onopen = () => {
    opened = true;
    sessionStorage.setItem(TOKEN_KEY, token);
    options.delete("token");
    const rest = options.toString();
    history.replaceState({ ...history.state, token }, "", rest ? `${location.pathname}?${rest}` : location.pathname);
    client.reset();
    const { width, height, scale } = page.view;
    send({ type: "hello", width, height, scale, mac: page.mac, touch: page.touch });
  };
  opening.onmessage = ({ data }) => {
    if (socket !== opening) return;
    unanswered = 0;
    try {
      if (typeof data === "string") {
        receive(JSON.parse(data));
      } else if (greeted) {
        stats.received(data.byteLength);
        client.message(new Uint8Array(data));
        if (client.has_pending()) wake();
      }
    } catch (error) {
      fail(error);
    }
  };
  opening.onclose = () => {
    if (socket !== opening) return;
    socket = null;
    greeted = false;
    unanswered = 0;
    tell("closed");
    if (farewell !== null) {
      notices.show(farewell, "Connect", connectNow);
    } else {
      reconnect(opened);
    }
  };
}

function connectNow() {
  attempts = 0;
  farewell = null;
  notices.show("Connecting");
  connect();
}

async function reconnect(opened) {
  const status = opened ? null : await ask("POST", `/ws?token=${encodeURIComponent(token)}`);
  if (socket || !client) return;
  if (status === 401) {
    farewell = "This address is no longer valid. Open the address the app printed when it started.";
    notices.show(farewell, "Connect", connectNow);
    return;
  }
  notices.show(framesDrawn > 0 ? "Reconnecting" : "Connecting");
  const delay = RETRY_DELAYS[Math.min(attempts, RETRY_DELAYS.length - 1)];
  attempts += 1;
  retry = setTimeout(connect, delay);
}

async function ask(method, address) {
  try {
    return (await fetch(address, { method, cache: "no-store", signal: AbortSignal.timeout(LONGEST_ANSWER) })).status;
  } catch {
    return null;
  }
}

function lose(opened) {
  disconnect();
  reconnect(opened);
}

async function testLink() {
  if (testing || !greeted) return;
  const tested = socket;
  testing = true;
  const status = await ask("HEAD", "/");
  testing = false;
  if (socket !== tested || !greeted) return;
  if (status === null) lose(true);
  else unanswered = 0;
}

function disconnect() {
  clearTimeout(retry);
  const closing = socket;
  socket = null;
  greeted = false;
  unanswered = 0;
  closing?.close();
  tell("closed");
}

function reload() {
  location.reload();
}

function fail(error) {
  console.error(error);
  cancelAnimationFrame(frameRequest);
  disconnect();
  client = null;
  notices.show("The picture stopped because of an error.", "Reload", reload);
}

async function begin() {
  const { deviceWidth, deviceHeight } = page.view;
  canvas.width = deviceWidth;
  canvas.height = deviceHeight;
  canvas.addEventListener("webglcontextlost", (event) => {
    event.preventDefault();
    rebuild();
  });
  const started = await start(canvas, options.get("backend") ?? "auto");
  started.resize(page.view.deviceWidth, page.view.deviceHeight);
  client = started;
  stats.backend = client.backend();
  stats.stale = 0;
}

async function rebuild() {
  if (rebuilding) return;
  rebuilding = true;
  disconnect();
  const lost = client;
  client = null;
  notices.show("Restarting the picture");
  if (document.hidden) await new Promise((done) => document.addEventListener("visibilitychange", done, { once: true }));
  const now = Date.now();
  rebuilds = rebuilds.filter((time) => now - time < 60000);
  rebuilds.push(now);
  try {
    if (rebuilds.length > REBUILDS_PER_MINUTE) throw new Error("the graphics were lost too often");
    lost?.free();
    const fresh = canvas.cloneNode(false);
    canvas.replaceWith(fresh);
    canvas = fresh;
    await begin();
    rebuilding = false;
    connect();
  } catch (error) {
    rebuilding = false;
    fail(error);
  }
}

function check() {
  if (client?.lost()) rebuild();
  else if (unanswered && performance.now() - unanswered > LONGEST_SILENCE) testLink();
}

async function main() {
  document.body.classList.toggle("touch", page.touch);
  document.getElementById("bar").hidden = !page.touch;
  measure();
  await load();
  await begin();
  const observer = new ResizeObserver((entries) => measure(entries.at(-1)));
  try {
    observer.observe(stage, { box: "device-pixel-content-box" });
  } catch {
    observer.observe(stage);
  }
  watchScale();
  listenToPointer(page);
  listenToTouch(page);
  listenToKeyboard(page);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) return;
    check();
    if (greeted) testLink();
    else if (!socket && !rebuilding && farewell === null) connect();
  });
  setInterval(check, 2000);
  stage.focus({ preventScroll: true });
  notices.show("Connecting");
  connect();
}

main().catch((error) => {
  console.error(error);
  notices.show(`This browser cannot draw the app: ${error}`, "Reload", reload);
});
