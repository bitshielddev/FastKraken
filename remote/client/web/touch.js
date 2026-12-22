import { capture, place } from "./input.js";

const HOLD_TIME = 500;
const HOLD_DISTANCE = 8;
const DOUBLE_TAP_TIME = 300;
const DOUBLE_TAP_DISTANCE = 24;
const TAP_ANSWER_TIME = 700;
const REOPEN_DELAY = 250;
const KEYBOARD_HEIGHT = 80;
const KEYBOARD_ROOM = 480;
const CARET_MARGIN = 12;
const FILLER = " ".repeat(32);
const FILLER_LEAST = 8;
const TYPED_MOST = 400;
const NO_MODIFIERS = { control: false, alt: false, shift: false, platform: false };

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

function characters(text) {
  return Array.from(graphemes.segment(text), ({ segment }) => segment);
}

export function press(page, key) {
  page.input({ type: "key_down", key, key_char: null, held: false, mods: NO_MODIFIERS });
  page.input({ type: "key_up", key, mods: NO_MODIFIERS });
}

export function listenToTouch(page) {
  const typing = createTyping(page);
  listenToFingers(page, typing);
  listenToButtons(page, typing);
  if (page.touch) listenToBack(page);
}

function listenToBack(page) {
  let guarded = history.state?.guard === true;
  let isOwn = false;

  function guard() {
    if (isOwn || page.options.has("token") || !navigator.userActivation?.isActive) return;
    history.pushState({ ...history.state, guard: true }, "");
    guarded = true;
    isOwn = true;
  }

  document.addEventListener("click", guard);
  document.addEventListener("pointerup", guard);
  window.addEventListener("popstate", () => {
    if (!guarded) {
      if (history.state?.guard) history.back();
      return;
    }
    guarded = false;
    isOwn = false;
    press(page, "escape");
    page.notices.hint("Go back again to leave");
  });
}

function listenToFingers(page, typing) {
  const { stage } = page;
  const fingers = new Map();
  let nextId = Date.now();
  let lastTap = null;
  let gripping = false;
  let dragging = 0;

  function touch(finger, phase, event) {
    page.input({ type: "touch", id: finger.id, phase, ...place(page, event) });
  }

  function forget(pointerId) {
    const finger = fingers.get(pointerId);
    clearTimeout(finger?.timer);
    fingers.delete(pointerId);
    return finger;
  }

  function startOf(event) {
    const start = { clientX: event.clientX, clientY: event.clientY };
    if (!lastTap || event.timeStamp - lastTap.time > DOUBLE_TAP_TIME) return start;
    const { clientX, clientY } = lastTap.start;
    const near = Math.hypot(event.clientX - clientX, event.clientY - clientY) <= DOUBLE_TAP_DISTANCE;
    return near ? { clientX, clientY } : start;
  }

  function grip() {
    const [first, second] = fingers.values();
    const box = stage.getBoundingClientRect();
    return {
      x: ((first.x + second.x) / 2 - box.left) * devicePixelRatio,
      y: ((first.y + second.y) / 2 - box.top) * devicePixelRatio,
      span: Math.max(1, Math.hypot(first.x - second.x, first.y - second.y)),
    };
  }

  function join(event) {
    letGo();
    for (const finger of fingers.values()) {
      clearTimeout(finger.timer);
      if (!finger.held && !finger.paired) touch(finger, "cancelled", { clientX: finger.x, clientY: finger.y });
      finger.paired = true;
    }
    fingers.set(event.pointerId, { x: event.clientX, y: event.clientY, paired: true });
    if (fingers.size !== 2) return;
    gripping = true;
    page.lens.grab(grip());
  }

  function drag() {
    cancelAnimationFrame(dragging);
    dragging = 0;
    page.lens.drag(grip());
  }

  function letGo() {
    if (dragging) drag();
    if (gripping) page.lens.drop();
    gripping = false;
  }

  function hold(finger) {
    finger.held = true;
    typing.held();
    touch(finger, "cancelled", finger.start);
    const at = { ...place(page, finger.start), mods: NO_MODIFIERS };
    page.input({ type: "mouse_move", pressed: null, ...at });
    page.input({ type: "mouse_down", button: "right", clicks: 1, ...at });
    page.input({ type: "mouse_up", button: "right", clicks: 1, ...at });
  }

  stage.addEventListener("pointerdown", (event) => {
    if (event.pointerType !== "touch") return;
    event.preventDefault();
    capture(stage, event);
    if (fingers.size > 0) {
      join(event);
      return;
    }
    typing.touched();
    const start = startOf(event);
    const finger = { id: nextId, start, x: event.clientX, y: event.clientY, moved: false, held: false, timer: 0 };
    lastTap = null;
    nextId += 1;
    finger.timer = setTimeout(hold, HOLD_TIME, finger);
    fingers.set(event.pointerId, finger);
    touch(finger, "started", start);
  });

  stage.addEventListener("pointermove", (event) => {
    if (event.pointerType !== "touch") return;
    event.preventDefault();
    const finger = fingers.get(event.pointerId);
    if (!finger) return;
    if (finger.paired) {
      finger.x = event.clientX;
      finger.y = event.clientY;
      if (gripping && !dragging) dragging = requestAnimationFrame(drag);
      return;
    }
    if (finger.held) return;
    if (!finger.moved) {
      const distance = Math.hypot(event.clientX - finger.x, event.clientY - finger.y);
      if (distance <= HOLD_DISTANCE) return;
      finger.moved = true;
      clearTimeout(finger.timer);
    }
    touch(finger, "moved", event);
  });

  stage.addEventListener("pointerup", (event) => {
    if (event.pointerType !== "touch") return;
    event.preventDefault();
    if (fingers.get(event.pointerId)?.paired) letGo();
    const finger = forget(event.pointerId);
    if (!finger || finger.held || finger.paired) return;
    if (!finger.moved) {
      typing.tapped(place(page, finger.start));
      lastTap = { time: event.timeStamp, start: finger.start };
    }
    touch(finger, "ended", finger.moved ? event : finger.start);
  });

  stage.addEventListener("pointercancel", (event) => {
    if (event.pointerType !== "touch") return;
    if (fingers.get(event.pointerId)?.paired) letGo();
    const finger = forget(event.pointerId);
    if (finger && !finger.held && !finger.paired) touch(finger, "cancelled", event);
  });

  page.observers.add((kind) => {
    if (kind !== "closed") return;
    letGo();
    for (const pointerId of [...fingers.keys()]) forget(pointerId);
  });
}

function createTyping(page) {
  const { stage } = page;
  const area = document.getElementById("typing");
  let active = false;
  let caret = null;
  let known = "";
  let filler = 0;
  let at = 0;
  let composing = false;
  let enterSent = false;
  let tap = null;
  let heldAt = -TAP_ANSWER_TIME;
  let reopening = 0;

  function fill() {
    known = FILLER;
    filler = FILLER.length;
    at = FILLER.length;
    composing = false;
    area.value = FILLER;
    area.setSelectionRange(FILLER.length, FILLER.length);
  }

  function fillIfNeeded() {
    if (composing) return;
    if (filler < FILLER_LEAST || known.length > FILLER.length + TYPED_MOST) fill();
  }

  function armed() {
    return area.getAttribute("inputmode") !== "none";
  }

  function onScreen() {
    const viewport = window.visualViewport;
    return Boolean(viewport) && window.innerHeight - viewport.height * viewport.scale > KEYBOARD_HEIGHT;
  }

  function settle() {
    if (!caret) return;
    const { cssWidth, cssHeight } = page.view;
    const start = page.lens.shown(caret.x, caret.y);
    const end = page.lens.shown(caret.x, caret.y + caret.height);
    const top = Math.min(Math.max(start.y - CARET_MARGIN, 0), cssHeight - 1);
    const bottom = Math.min(end.y + CARET_MARGIN, cssHeight);
    area.style.left = `${Math.min(Math.max(start.x, 0), cssWidth - 1)}px`;
    area.style.top = `${top}px`;
    area.style.height = `${Math.max(1, bottom - top)}px`;
  }

  function follow() {
    if (!caret) return;
    page.lens.reveal(caret);
    settle();
    reveal();
  }

  function reveal() {
    if (document.activeElement === area && onScreen()) area.scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  function open() {
    clearTimeout(reopening);
    area.setAttribute("inputmode", "text");
    follow();
    fill();
    if (document.activeElement === area) area.blur();
    area.focus({ preventScroll: false });
  }

  function close() {
    clearTimeout(reopening);
    area.setAttribute("inputmode", "none");
    if (document.activeElement !== area) return;
    area.blur();
    stage.focus({ preventScroll: true });
  }

  function opensFor(began) {
    if (performance.now() - heldAt < TAP_ANSWER_TIME) return false;
    const answersTap = tap !== null && performance.now() - tap.time < TAP_ANSWER_TIME;
    if (answersTap && page.cursor === "text") return began || !onScreen();
    return began && window.innerHeight >= KEYBOARD_ROOM;
  }

  function reopen() {
    if (page.touch && active && page.cursor === "text" && !onScreen()) open();
  }

  function textInput({ active: wanted, x, y, width, height }) {
    const began = wanted && !active;
    const answersTap = tap !== null && performance.now() - tap.time < TAP_ANSWER_TIME;
    active = wanted;
    if (!wanted) caret = null;
    else if (width > 0 || height > 0) caret = { x, y, height };
    else if (answersTap) caret = { ...tap.place, height: 0 };
    if (!page.touch) return;
    if (!wanted) {
      close();
    } else if (opensFor(began)) {
      open();
      tap = null;
    } else {
      follow();
    }
  }

  function moveTo(index) {
    const key = index < at ? "left" : "right";
    const passed = known.slice(Math.min(index, at), Math.max(index, at));
    for (let count = characters(passed).length; count > 0; count -= 1) press(page, key);
    at = index;
  }

  function followCaret() {
    if (composing || document.activeElement !== area || area.value !== known) return;
    if (area.selectionStart === area.selectionEnd) moveTo(area.selectionStart);
  }

  function edited() {
    const value = area.value;
    const rest = value.slice(area.selectionEnd);
    const kept = known.endsWith(rest) ? rest.length : 0;
    const before = characters(known.slice(0, known.length - kept));
    const after = characters(value.slice(0, value.length - kept));
    let shared = 0;
    tap = null;
    while (shared < before.length && before[shared] === after[shared]) shared += 1;
    if (shared < before.length || shared < after.length) moveTo(known.length - kept);
    const typed = before.length - Math.max(shared, Math.min(filler, before.length));
    const reached = shared < Math.min(filler, before.length);
    known = value;
    filler = Math.min(filler, shared);
    at = value.length - kept;
    for (let count = typed || Number(reached); count > 0; count -= 1) press(page, "backspace");
    const added = after.slice(shared).join("");
    if (added === "\n") press(page, "enter");
    else if (added) page.input({ type: "text", text: added });
    fillIfNeeded();
  }

  function isUnclear(event) {
    return event.isComposing || event.keyCode === 229 || event.key === "Unidentified";
  }

  area.addEventListener("keydown", (event) => {
    enterSent = false;
    if (isUnclear(event)) event.stopPropagation();
    else if (event.key === "Enter") enterSent = true;
  });
  area.addEventListener("keyup", (event) => {
    if (isUnclear(event)) event.stopPropagation();
  });
  area.addEventListener("beforeinput", (event) => {
    if (event.inputType !== "insertLineBreak" && event.inputType !== "insertParagraph") return;
    event.preventDefault();
    if (!enterSent) press(page, "enter");
    enterSent = false;
  });
  area.addEventListener("input", edited);
  document.addEventListener("selectionchange", followCaret);
  window.visualViewport?.addEventListener("resize", reveal);
  area.addEventListener("compositionstart", () => {
    composing = true;
  });
  area.addEventListener("compositionend", () => {
    composing = false;
    edited();
  });

  page.observers.add((kind, detail) => {
    if (kind === "message" && detail.type === "text_input") textInput(detail);
    if (kind === "view") follow();
    if (kind === "moved") settle();
    if (kind === "closed" || (kind === "message" && detail.type === "hello")) fill();
  });
  fill();

  return {
    touched() {
      fill();
      if (armed() && !onScreen()) area.setAttribute("inputmode", "none");
    },
    tapped(place) {
      tap = { time: performance.now(), place };
      clearTimeout(reopening);
      reopening = setTimeout(reopen, REOPEN_DELAY);
    },
    held() {
      heldAt = performance.now();
    },
    toggle() {
      if (armed() && document.activeElement === area && onScreen()) close();
      else open();
    },
  };
}

function listenToButtons(page, typing) {
  const bar = document.getElementById("bar");
  const button = (name) => document.getElementById(name);

  function zoom(change) {
    const { smaller, larger } = page.lens.zoom(change);
    button("smaller").disabled = !smaller;
    button("larger").disabled = !larger;
  }

  for (const type of ["pointerdown", "mousedown"]) {
    bar.addEventListener(type, (event) => event.preventDefault());
  }
  button("keyboard").addEventListener("click", () => typing.toggle());
  button("escape").addEventListener("click", () => press(page, "escape"));
  button("smaller").addEventListener("click", () => zoom(1));
  button("larger").addEventListener("click", () => zoom(-1));
  page.observers.add((kind) => {
    if (kind === "view") zoom(0);
  });
  zoom(0);
}
