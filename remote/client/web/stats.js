const DELAYS_KEPT = 200;

function part(sorted, share) {
  if (sorted.length === 0) return null;
  return sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * share))];
}

function rounded(value) {
  return value === null ? null : Math.round(value * 10) / 10;
}

export function createStats(visible) {
  const panel = document.getElementById("stats");
  const waiting = new Map();
  let delays = [];
  let recent = [];
  let tiles = 0;
  let window = fresh();

  function fresh() {
    return { began: performance.now(), frames: 0, first: 0, last: 0, bytes: 0, largest: 0, received: 0, drawing: 0, slowest: 0 };
  }

  const stats = {
    backend: "",
    stale: 0,
    sent(seq) {
      waiting.set(seq, performance.now());
    },
    received(bytes) {
      window.received += bytes;
    },
    drawn(totals, drawing) {
      const now = performance.now();
      tiles = totals.tiles;
      stats.tileBytes = totals.tile_bytes;
      stats.skippedPaths = totals.skipped_paths;
      if (totals.stale !== stats.stale) return;
      if (totals.seq !== 0) {
        const sent = waiting.get(totals.seq);
        if (sent !== undefined) delays.push(now - sent);
        delays = delays.slice(-DELAYS_KEPT);
        for (const seq of waiting.keys()) if (seq <= totals.seq) waiting.delete(seq);
      }
      if (visible) recent.push(now);
      if (window.frames === 0) window.first = now;
      window.last = now;
      window.frames += 1;
      window.bytes += totals.frame_bytes;
      window.largest = Math.max(window.largest, totals.frame_bytes);
      window.drawing += drawing;
      window.slowest = Math.max(window.slowest, drawing);
    },
    restart() {
      window = fresh();
      delays = [];
      waiting.clear();
    },
    summary() {
      const sorted = delays.toSorted((a, b) => a - b);
      const seconds = (window.last - window.first) / 1000;
      return {
        backend: stats.backend,
        seconds: rounded((performance.now() - window.began) / 1000),
        frames: window.frames,
        frames_per_second: seconds > 0 ? rounded((window.frames - 1) / seconds) : null,
        frame_kilobytes: window.frames > 0 ? rounded(window.bytes / window.frames / 1024) : null,
        largest_frame_kilobytes: rounded(window.largest / 1024),
        received_kilobytes: rounded(window.received / 1024),
        delays: sorted.length,
        delay_median_ms: rounded(part(sorted, 0.5)),
        delay_95_ms: rounded(part(sorted, 0.95)),
        draw_ms: window.frames > 0 ? rounded(window.drawing / window.frames) : null,
        slowest_draw_ms: rounded(window.slowest),
        tiles,
        tile_kilobytes: rounded((stats.tileBytes ?? 0) / 1024),
        stale_frames: stats.stale,
        skipped_paths: stats.skippedPaths ?? 0,
      };
    },
  };

  if (visible) {
    panel.hidden = false;
    setInterval(() => {
      const now = performance.now();
      recent = recent.filter((time) => now - time < 1000);
      const { frame_kilobytes, largest_frame_kilobytes, delay_median_ms, delay_95_ms, draw_ms } = stats.summary();
      panel.textContent = [
        `${stats.backend}  ${recent.length} frames/s`,
        `${frame_kilobytes ?? "-"} KB/frame, largest ${largest_frame_kilobytes}`,
        `delay ${delay_median_ms ?? "-"} ms, 95% ${delay_95_ms ?? "-"}`,
        `draw ${draw_ms ?? "-"} ms, ${tiles} tiles`,
      ].join("\n");
    }, 500);
  }
  return stats;
}
