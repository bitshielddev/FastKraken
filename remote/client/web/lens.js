const LEAST_WIDTH = 860;
const LEAST_HEIGHT = 520;
const LEAST_FIT = 1 / 1.6;
const MOST_FIT = 2.5;
const LONGEST_SIDE = 4096;
const ZOOM_STEP = 1.15;
const ZOOM_KEY = "fk-remote-zoom";
const PINCH_LEAST = 1.1;
const SMALL_PRINT = 1.5;
const CARET_ROOM = 48;

function clamp(number, least, most) {
  return Math.min(Math.max(number, least), most);
}

function stepsTo(change) {
  return Math.log(change) / Math.log(ZOOM_STEP);
}

function limits(least) {
  const nearest = Math.min(least, Math.max(LEAST_FIT, (devicePixelRatio * LEAST_WIDTH) / LONGEST_SIDE));
  const farthest = Math.max(MOST_FIT, least);
  const first = Math.floor(stepsTo(nearest / least) + 1e-6);
  const last = Math.ceil(stepsTo(farthest / least) - 1e-6);
  return { nearest, farthest, first, last };
}

function deviceLength(length, exact) {
  const expected = length * devicePixelRatio;
  return Math.abs(exact - expected) < 2 ? exact : Math.round(expected);
}

export function createLens(page, resized) {
  const { stage } = page;
  let steps = page.touch ? Number.parseInt(localStorage.getItem(ZOOM_KEY) ?? "0", 10) || 0 : 0;
  let offset = { x: 0, y: 0 };
  let grip = null;

  function isWhole() {
    const { stageWidth, stageHeight, deviceWidth, deviceHeight } = page.view;
    return deviceWidth === stageWidth && deviceHeight === stageHeight;
  }

  function lay(size = 1) {
    const { stageWidth, stageHeight, deviceWidth, deviceHeight } = page.view;
    const { style } = page.canvas;
    const x = clamp(offset.x, 0, Math.max(0, deviceWidth * size - stageWidth));
    const y = clamp(offset.y, 0, Math.max(0, deviceHeight * size - stageHeight));
    offset = size === 1 ? { x: Math.round(x), y: Math.round(y) } : { x, y };
    if (size === 1 && isWhole()) {
      style.width = style.height = style.transform = "";
    } else {
      style.width = `${deviceWidth / devicePixelRatio}px`;
      style.height = `${deviceHeight / devicePixelRatio}px`;
      style.transform = `translate(${-offset.x / devicePixelRatio}px, ${-offset.y / devicePixelRatio}px) scale(${size})`;
    }
  }

  function measure(exact) {
    const box = stage.getBoundingClientRect();
    if (box.width < 1 || box.height < 1) return;
    const stageWidth = deviceLength(box.width, exact?.inlineSize);
    const stageHeight = deviceLength(box.height, exact?.blockSize);
    const least = Math.max(1, LEAST_WIDTH / box.width, LEAST_HEIGHT / box.height);
    const { nearest, farthest, first, last } = limits(least);
    const fit = clamp(least * ZOOM_STEP ** clamp(steps, first, last), nearest, farthest);
    const scale = devicePixelRatio / fit;
    const isNear = fit < least;
    const deviceWidth = isNear ? Math.max(stageWidth, Math.ceil(LEAST_WIDTH * scale)) : stageWidth;
    const deviceHeight = isNear ? Math.max(stageHeight, Math.ceil(LEAST_HEIGHT * scale)) : stageHeight;
    const old = page.view;
    page.view = {
      width: deviceWidth / scale,
      height: deviceHeight / scale,
      scale,
      fit,
      least,
      cssWidth: box.width,
      cssHeight: box.height,
      stageWidth,
      stageHeight,
      deviceWidth,
      deviceHeight,
    };
    if (["scale", "stageWidth", "stageHeight", "deviceWidth", "deviceHeight"].every((name) => old[name] === page.view[name])) return;
    offset = { x: (offset.x * scale) / old.scale, y: (offset.y * scale) / old.scale };
    lay();
    resized();
  }

  function zoom(change, from = { x: page.view.stageWidth / 2, y: 0 }, to = from) {
    const { scale, stageWidth, stageHeight } = page.view;
    const { first, last } = limits(page.view.least);
    const now = clamp(steps, first, last);
    const next = clamp(now + change, first, last);
    if (next !== now) {
      const wasWhole = isWhole();
      const at = { x: (offset.x + from.x) / scale, y: (offset.y + from.y) / scale };
      steps = next;
      localStorage.setItem(ZOOM_KEY, String(steps));
      measure({ inlineSize: stageWidth, blockSize: stageHeight });
      moveTo({ x: at.x * page.view.scale - to.x, y: at.y * page.view.scale - to.y });
      if (wasWhole && !isWhole()) page.notices.hint("Move the view with two fingers");
    }
    return { smaller: next < last, larger: next > first };
  }

  function moveTo(place, size) {
    offset = place;
    lay(size);
    page.tell("moved");
  }

  return {
    measure,
    zoom,
    lay,
    invite() {
      if (!page.touch || localStorage.getItem(ZOOM_KEY) !== null || page.view.fit < SMALL_PRINT) return;
      page.notices.hint("Pinch to make it larger");
    },
    shown(x, y) {
      const { fit } = page.view;
      return { x: x / fit - offset.x / devicePixelRatio, y: y / fit - offset.y / devicePixelRatio };
    },
    reveal({ x, y, height }) {
      if (grip || isWhole()) return;
      const { scale, stageWidth, stageHeight } = page.view;
      const room = CARET_ROOM * devicePixelRatio;
      const near = (start, end, seen, length) => Math.max(Math.min(seen, start - room), end + room - length);
      moveTo({
        x: near(x * scale, x * scale, offset.x, stageWidth),
        y: near(y * scale, (y + height) * scale, offset.y, stageHeight),
      });
    },
    grab(from) {
      grip = { from, to: from, start: offset, size: 1, isPinch: false };
    },
    drag(to) {
      if (!grip) return;
      const { from, start } = grip;
      const change = to.span / from.span;
      if (!grip.isPinch && (change > PINCH_LEAST || change < 1 / PINCH_LEAST)) {
        grip.isPinch = true;
        from.span *= change > 1 ? PINCH_LEAST : 1 / PINCH_LEAST;
      }
      const { fit, least } = page.view;
      const { nearest } = limits(least);
      grip.to = to;
      grip.size = grip.isPinch ? clamp(to.span / from.span, Math.min(1, fit / least), fit / nearest) : 1;
      moveTo({ x: (start.x + from.x) * grip.size - to.x, y: (start.y + from.y) * grip.size - to.y }, grip.size);
    },
    drop() {
      if (!grip) return;
      const { from, to, start, size } = grip;
      const old = page.view;
      grip = null;
      offset = start;
      zoom(-Math.round(stepsTo(size)), from, to);
      if (page.view === old) moveTo({ x: start.x + from.x - to.x, y: start.y + from.y - to.y });
    },
  };
}
