const CLICK_INTERVAL = 400;
const CLICK_DISTANCE = 5;
const BUTTONS = ["left", "middle", "right"];
const NO_MODIFIERS = { control: false, alt: false, shift: false, platform: false };
const MODIFIER_KEYS = ["control", "alt", "shift", "platform", "capslock", "compose", "process", "dead", "unidentified"];
const LETTER_OR_DIGIT = /^(Key[A-Z]|Digit[0-9])$/;
const NAMED_KEYS = new Map([
  [" ", "space"],
  ["ArrowLeft", "left"],
  ["ArrowRight", "right"],
  ["ArrowUp", "up"],
  ["ArrowDown", "down"],
  ["Meta", "platform"],
]);

function modifiersOf(event) {
  return { control: event.ctrlKey, alt: event.altKey, shift: event.shiftKey, platform: event.metaKey };
}

function forApp(modifiers, mac) {
  if (mac || !modifiers.control || modifiers.alt) return modifiers;
  return { ...modifiers, control: false, platform: true };
}

let layout = null;

function keyName(event, mac) {
  if (mac && event.altKey && LETTER_OR_DIGIT.test(event.code)) {
    return layout?.get(event.code) ?? event.code.at(-1).toLowerCase();
  }
  return NAMED_KEYS.get(event.key) ?? event.key.toLowerCase();
}

function isModifierKey(key) {
  return MODIFIER_KEYS.includes(key);
}

function keystrokeModifiers(key, modifiers) {
  const symbol = [...key].length === 1 && key.toLowerCase() === key.toUpperCase();
  return symbol && modifiers.shift ? { ...modifiers, shift: false } : modifiers;
}

function keyCharacter(event, key) {
  const { control, alt, platform } = modifiersOf(event);
  if ((platform || control) && !(control && alt)) return null;
  if (isModifierKey(key)) return null;
  if (key === "space") return " ";
  return [...event.key].length === 1 ? event.key : null;
}

function isPaste(event, mac) {
  const { control, alt, shift, platform } = modifiersOf(event);
  return keyName(event, mac) === "v" && !alt && !shift && (mac ? platform && !control : control && !platform);
}

function isForBrowser(event, mac) {
  if (isPaste(event, mac)) return true;
  const { control, alt, shift, platform } = modifiersOf(event);
  const command = mac ? platform : control;
  const code = event.code;
  if (code === "F5" || code === "F12") return true;
  if (command && !alt && code === "KeyR") return true;
  return command && (mac ? alt : shift) && ["KeyI", "KeyJ", "KeyC"].includes(code);
}

export function place(page, event) {
  const box = page.canvas.getBoundingClientRect();
  return { x: (event.clientX - box.left) * page.view.fit, y: (event.clientY - box.top) * page.view.fit };
}

export function capture(element, { pointerId }) {
  try {
    element.setPointerCapture(pointerId);
  } catch (error) {
    if (error.name !== "NotFoundError") throw error;
  }
}

export function listenToPointer(page) {
  const { stage, mac } = page;
  let pressed = null;
  let clicks = { x: 0, y: 0, time: 0, count: 0 };

  function countClick(event) {
    const near = Math.hypot(event.clientX - clicks.x, event.clientY - clicks.y) < CLICK_DISTANCE;
    const soon = event.timeStamp - clicks.time < CLICK_INTERVAL;
    clicks = { x: event.clientX, y: event.clientY, time: event.timeStamp, count: near && soon ? clicks.count + 1 : 1 };
    return clicks.count;
  }

  function mouse(type, event, fields) {
    page.input({ type, ...place(page, event), ...fields, mods: forApp(modifiersOf(event), mac) });
  }

  function pressAs(button, event) {
    return mac && button === "left" && event.ctrlKey ? "right" : button;
  }

  function release(type, event) {
    const mods = forApp(modifiersOf(event), mac);
    if (mac && pressed.swapped) mods.control = false;
    page.input({ type, ...place(page, event), button: pressed.button, clicks: pressed.clicks, mods });
  }

  stage.addEventListener("pointermove", (event) => {
    if (event.pointerType === "touch") return;
    event.preventDefault();
    mouse("mouse_move", event, { pressed: pressed?.button ?? null });
  });

  stage.addEventListener("pointerdown", (event) => {
    if (event.pointerType === "touch") return;
    event.preventDefault();
    stage.focus({ preventScroll: true });
    const button = BUTTONS[event.button];
    if (!button) return;
    capture(stage, event);
    const count = countClick(event);
    const seen = pressAs(button, event);
    pressed = { button: seen, clicks: seen === button ? count : 1, swapped: seen !== button };
    release("mouse_down", event);
  });

  stage.addEventListener("pointerup", (event) => {
    if (event.pointerType === "touch") return;
    event.preventDefault();
    if (!pressed) return;
    release("mouse_up", event);
    pressed = null;
  });

  stage.addEventListener("pointercancel", (event) => {
    if (event.pointerType === "touch") return;
    if (pressed) release("mouse_up", event);
    pressed = null;
    page.input({ type: "mouse_leave" });
  });

  stage.addEventListener("pointerleave", (event) => {
    if (event.pointerType !== "touch") page.input({ type: "mouse_leave" });
  });

  stage.addEventListener(
    "wheel",
    (event) => {
      event.preventDefault();
      const lines = event.deltaMode === WheelEvent.DOM_DELTA_LINE;
      const unit = lines ? 1 : event.deltaMode === WheelEvent.DOM_DELTA_PAGE ? page.view.height : page.view.fit;
      mouse("scroll", event, { dx: -event.deltaX * unit, dy: -event.deltaY * unit, lines });
    },
    { passive: false },
  );

  for (const type of ["contextmenu", "dragover", "drop"]) {
    document.addEventListener(type, (event) => event.preventDefault());
  }

  page.observers.add((kind) => {
    if (kind === "closed") pressed = null;
  });
}

export function listenToKeyboard(page) {
  const { stage, mac } = page;
  let held = NO_MODIFIERS;
  navigator.keyboard?.getLayoutMap?.().then(
    (map) => {
      layout = map;
    },
    () => {},
  );

  function hold(modifiers) {
    if (Object.keys(NO_MODIFIERS).every((name) => held[name] === modifiers[name])) return;
    held = modifiers;
    page.input({ type: "modifiers", mods: held });
  }

  stage.addEventListener("keydown", (event) => {
    const modifiers = forApp(modifiersOf(event), mac);
    hold(modifiers);
    if (isForBrowser(event, mac)) return;
    event.preventDefault();
    const key = keyName(event, mac);
    if (isModifierKey(key) || event.isComposing) return;
    const key_char = keyCharacter(event, key);
    page.input({ type: "key_down", key, key_char, held: event.repeat, mods: keystrokeModifiers(key, modifiers) });
  });

  stage.addEventListener("keyup", (event) => {
    const modifiers = forApp(modifiersOf(event), mac);
    hold(modifiers);
    if (isForBrowser(event, mac)) return;
    event.preventDefault();
    const key = keyName(event, mac);
    if (isModifierKey(key) || event.isComposing) return;
    page.input({ type: "key_up", key, mods: keystrokeModifiers(key, modifiers) });
  });

  document.addEventListener("paste", (event) => {
    event.preventDefault();
    const text = event.clipboardData?.getData("text/plain");
    if (text) page.input({ type: "paste", text });
  });

  window.addEventListener("blur", () => {
    page.input({ type: "mouse_leave" });
    held = NO_MODIFIERS;
    page.input({ type: "modifiers", mods: held });
  });

  page.observers.add((kind) => {
    if (kind === "closed") held = NO_MODIFIERS;
  });
}
