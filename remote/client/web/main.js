import load, { start } from "./pkg/fk_remote_client.js";

const canvas = document.getElementById("screen");
const options = new URLSearchParams(location.search);

function fit() {
  canvas.width = Math.round(canvas.clientWidth * devicePixelRatio);
  canvas.height = Math.round(canvas.clientHeight * devicePixelRatio);
}

fit();
await load();
const client = await start(canvas, options.get("backend") ?? "auto");
client.draw();
canvas.focus();
