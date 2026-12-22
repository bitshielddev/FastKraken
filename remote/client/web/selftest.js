const TARGET = { x: 116, y: 260 };
const LINK = { x: 284, y: 260 };
const FIELD = { x: 176, y: 322 };
const LIST = { x: 612, y: 400 };
const EMPTY = { x: 380, y: 420 };
const FINGER_TRAVEL = 160;
const PINCH_SPANS = [80, 150];

const pause = (time) => new Promise((done) => setTimeout(done, time));
const nextFrame = () => new Promise((done) => requestAnimationFrame(done));

function createHand(page) {
  const { canvas } = page;
  const area = document.getElementById("typing");

  function client({ x, y }) {
    const box = canvas.getBoundingClientRect();
    return { clientX: box.left + x / page.view.fit, clientY: box.top + y / page.view.fit };
  }

  function pointer(type, place, more) {
    canvas.dispatchEvent(
      new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 1, ...client(place), ...more }),
    );
  }

  function key(target, type, name, more) {
    target.dispatchEvent(new KeyboardEvent(type, { bubbles: true, cancelable: true, key: name, ...more }));
  }

  const hand = {
    area,
    async settle() {
      let frames = -1;
      while (frames !== page.stats.summary().frames) {
        frames = page.stats.summary().frames;
        await pause(250);
      }
    },
    move(place, buttons = 0) {
      pointer("pointermove", place, { pointerType: "mouse", buttons });
    },
    async click(place) {
      hand.move(place);
      pointer("pointerdown", place, { pointerType: "mouse", button: 0, buttons: 1 });
      pointer("pointerup", place, { pointerType: "mouse", button: 0 });
      await hand.settle();
    },
    async type(name, more = {}) {
      key(page.stage, "keydown", name, more);
      key(page.stage, "keyup", name, more);
      await nextFrame();
    },
    async command(name, code) {
      const held = page.mac ? { metaKey: true } : { ctrlKey: true };
      key(page.stage, "keydown", page.mac ? "Meta" : "Control", held);
      await hand.type(name, { code, ...held });
      key(page.stage, "keyup", page.mac ? "Meta" : "Control", {});
      await hand.settle();
    },
    wheel(place, deltaY) {
      canvas.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY, ...client(place) }));
    },
    touch(type, place, pointerId = 11) {
      pointer(type, place, { pointerType: "touch", pointerId, isPrimary: true, button: type === "pointermove" ? -1 : 0 });
    },
    async tap(place) {
      hand.touch("pointerdown", place);
      await pause(60);
      hand.touch("pointerup", place);
      await hand.settle();
    },
    async twoFingers(spans, { x, y }) {
      const box = page.stage.getBoundingClientRect();
      const steps = 10;
      const finger = (type, pointerId, side, step) => {
        const span = spans[0] + ((spans[1] - spans[0]) * step) / steps;
        const clientX = box.left + box.width / 2 + (x * step) / steps + (side * span) / 2;
        const clientY = box.top + box.height / 2 + (y * step) / steps;
        const place = { pointerType: "touch", pointerId, clientX, clientY };
        canvas.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, ...place }));
      };
      const both = (type, step) => [-1, 1].forEach((side) => finger(type, 22 + side, side, step));
      both("pointerdown", 0);
      for (let step = 1; step <= steps; step += 1) {
        await nextFrame();
        both("pointermove", step);
      }
      both("pointerup", steps);
      await hand.settle();
    },
    async edit(value) {
      area.value = value;
      area.setSelectionRange(value.length, value.length);
      area.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText" }));
      await pause(60);
    },
    paste(text) {
      const clipboardData = new DataTransfer();
      clipboardData.setData("text/plain", text);
      page.stage.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }));
    },
  };
  return hand;
}

async function input(page, hand) {
  await hand.click(TARGET);
  await hand.click(FIELD);
  await hand.type("h", { code: "KeyH" });
  await hand.type("i", { code: "KeyI" });
  await hand.type("!", { code: "Digit1", shiftKey: true });
  await hand.type("Backspace", { code: "Backspace" });
  for (let count = 0; count < 3; count += 1) {
    hand.wheel(LIST, 60);
    await nextFrame();
  }
  hand.move(TARGET);
  await hand.settle();
  return { expected: "clicks 1, the field holds hi, the list starts below row 0, the target is green" };
}

async function extras(page, hand, messages) {
  const last = (type) => messages.findLast((message) => message.type === type);
  hand.move(EMPTY);
  await hand.settle();
  const cursor_elsewhere = page.cursor;
  hand.move(FIELD);
  await hand.settle();
  const cursor_over_field = page.cursor;
  hand.move(LINK);
  await hand.settle();
  const cursor_over_link = page.cursor;
  await hand.click(FIELD);
  for (const letter of "copied") await hand.type(letter, { code: `Key${letter.toUpperCase()}` });
  await hand.command("a", "KeyA");
  await hand.command("c", "KeyC");
  const clipboard = last("clipboard")?.text ?? null;
  hand.paste("pasted");
  await hand.settle();
  await hand.click(LINK);
  const link = document.querySelector("#link a").getAttribute("href");
  return {
    expected: "the field holds pasted, links 1",
    cursor_elsewhere,
    cursor_over_field,
    cursor_over_link,
    clipboard,
    open_url: last("open_url")?.url ?? null,
    link,
    title: document.title,
  };
}

async function touch(page, hand, messages) {
  const { area } = hand;
  await hand.tap(TARGET);
  const title_after_tap = document.title;
  const steps = 10;
  hand.touch("pointerdown", LIST);
  for (let step = 1; step <= steps; step += 1) {
    await nextFrame();
    hand.touch("pointermove", { x: LIST.x, y: LIST.y - (FINGER_TRAVEL * step) / steps });
  }
  hand.touch("pointerup", { x: LIST.x, y: LIST.y - FINGER_TRAVEL });
  const framesAtRelease = page.stats.summary().frames;
  await pause(300);
  await hand.settle();
  const frames_after_release = page.stats.summary().frames - framesAtRelease;
  hand.touch("pointerdown", TARGET);
  await pause(700);
  hand.touch("pointermove", { x: TARGET.x + 40, y: TARGET.y });
  hand.touch("pointerup", { x: TARGET.x + 40, y: TARGET.y });
  await hand.settle();
  await hand.tap(FIELD);
  const text_inputs = messages.filter((message) => message.type === "text_input");
  const keyboard_wanted = document.activeElement === area && area.getAttribute("inputmode") !== "none";
  const { left, top } = area.style;
  const filler = area.value;
  await hand.edit(`${filler}hey`);
  await hand.edit(`${filler}hello `);
  await hand.edit(`${filler}hello`);
  await hand.settle();
  const typing_moved_to = area.style.left;
  return {
    expected: "clicks 1, right clicks 1, the field holds hello, the list moved further than the finger",
    title_after_tap,
    title: document.title,
    finger_travel: FINGER_TRAVEL,
    frames_after_release,
    text_inputs,
    keyboard_wanted,
    typing_at: { left, top },
    typing_moved_to,
  };
}

async function pinch(page, hand) {
  const place = () => {
    const [box, frame] = [page.canvas, page.stage].map((element) => element.getBoundingClientRect());
    return { left: box.left - frame.left, top: box.top - frame.top };
  };
  const whole = { ...page.view };
  await hand.twoFingers(PINCH_SPANS, { x: 0, y: 0 });
  const near = { ...page.view };
  await hand.twoFingers([100, 100], { x: -500, y: -500 });
  const far_corner = place();
  await hand.twoFingers([100, 100], { x: 500, y: 500 });
  const near_corner = place();
  await hand.tap(TARGET);
  const title_after_tap = document.title;
  await hand.twoFingers([...PINCH_SPANS].reverse(), { x: 0, y: 0 });
  const back = { ...page.view };
  return {
    expected: "larger by the pinch, never below 860 by 520, clicks 1, whole again at the end",
    size: [near.width, near.height],
    larger: whole.fit / near.fit,
    far_corner,
    near_corner,
    title_after_tap,
    whole_again: back.fit === whole.fit && back.deviceWidth === whole.deviceWidth,
  };
}

async function scroll(page, hand) {
  hand.move(LIST);
  await hand.settle();
  page.stats.restart();
  const began = performance.now();
  let direction = 1;
  let turns = 0;
  while (performance.now() - began < 5000) {
    hand.wheel(LIST, 24 * direction);
    turns += 1;
    if (turns % 150 === 0) direction = -direction;
    await nextFrame();
  }
  const measured = page.stats.summary();
  await hand.settle();
  return { expected: "the list moves throughout", wheel_events: turns, measured };
}

async function idle(page, hand) {
  await hand.settle();
  page.stats.restart();
  await pause(10000);
  return { expected: "no frames", measured: page.stats.summary() };
}

const TESTS = { input, extras, touch, pinch, scroll, idle };

export async function run(page, name) {
  const test = Object.hasOwn(TESTS, name) ? TESTS[name] : null;
  const messages = [];
  let result;
  page.observers.add((kind, detail) => {
    if (kind === "message") messages.push(detail);
  });
  try {
    if (!test) throw new Error(`there is no self-test named ${name}`);
    const hand = createHand(page);
    await hand.settle();
    page.stats.restart();
    result = await test(page, hand, messages);
    result.finished = true;
  } catch (error) {
    result = { finished: false, error: String(error) };
  }
  const { fit, scale, width, height, deviceWidth, deviceHeight } = page.view;
  result = { test: name, ...result, view: { fit, scale, width, height, deviceWidth, deviceHeight }, stats: page.stats.summary() };
  await page.shot();
  await page.post("result", JSON.stringify(result));
}
