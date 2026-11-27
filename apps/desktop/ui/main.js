// チャット画面。Rust 側の command (model_status / send_message / reset_conversation) と
// イベント (model-status) だけを知っている。推論・ツール実行はすべて Rust 側で行う。
const { invoke, Channel } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const log = document.getElementById("log");
const empty = document.getElementById("empty");
const statusEl = document.getElementById("status");
const input = document.getElementById("input");
const send = document.getElementById("send");
const form = document.getElementById("composer");
const reset = document.getElementById("reset");
const load = document.getElementById("load");
const suggestions = [...document.querySelectorAll(".suggestion")];

let ready = false;
let busy = false;

function updateControls() {
  const enabled = ready && !busy;
  input.disabled = !enabled;
  send.disabled = !enabled || input.value.trim() === "";
  reset.disabled = busy;
  suggestions.forEach((b) => (b.disabled = !enabled));
}

function showStatus(status) {
  statusEl.className = `status status-${status.state}`;
  load.hidden = status.state === "ready" || status.state === "loading";
  document.querySelector(".hint")?.toggleAttribute("hidden", status.state === "ready");
  if (status.state === "notLoaded") {
    statusEl.textContent = "モデル未読み込み";
  } else if (status.state === "loading") {
    statusEl.textContent = "モデル読み込み中…";
  } else if (status.state === "ready") {
    statusEl.textContent = `準備完了 (読み込み ${status.loadSecs.toFixed(1)} 秒)`;
    ready = true;
    input.focus();
  } else {
    statusEl.textContent = "モデルを読み込めません";
    load.textContent = "再試行";
    statusEl.title = status.message;
    appendError(status.message);
  }
  updateControls();
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function scrollToBottom() {
  log.scrollTop = log.scrollHeight;
}

function appendError(message) {
  empty.remove();
  const box = el("div", "msg msg-assistant");
  box.append(el("div", "bubble error-text", message));
  log.append(box);
  scrollToBottom();
}

// **強調** だけを太字にする (それ以外はテキストのまま表示する)
function renderText(target, text) {
  target.replaceChildren();
  text.split(/(\*\*[^*]+\*\*)/g).forEach((part) => {
    if (part.startsWith("**") && part.endsWith("**") && part.length > 4) {
      target.append(el("strong", null, part.slice(2, -2)));
    } else if (part) {
      target.append(document.createTextNode(part));
    }
  });
}

async function submit(text) {
  if (!ready || busy || !text.trim()) return;
  busy = true;
  input.value = "";
  autoGrow();
  updateControls();
  empty.remove();

  const userBox = el("div", "msg msg-user");
  userBox.append(el("div", "bubble", text));
  log.append(userBox);

  const box = el("div", "msg msg-assistant");
  const thinking = el("div", "thinking", "考え中");
  box.append(thinking);
  log.append(box);
  scrollToBottom();

  // rig-candle の Qwen3 はツール呼び出しを正しく解析するため 1 ターン分をまとめてから流す。
  // ターンごとに新しい吹き出しを作り、ツールの呼び出し・結果はその間に挟む
  let bubble = null;
  let buffer = "";
  const channel = new Channel();
  channel.onmessage = (event) => {
    if (event.event === "text") {
      if (!bubble) {
        bubble = el("div", "bubble");
        box.insertBefore(bubble, thinking);
        buffer = "";
      }
      buffer += event.text;
      renderText(bubble, buffer.replace(/^\s+/, ""));
    } else if (event.event === "toolCall") {
      bubble = null;
      const chip = el("div", "tool");
      chip.append("🔧 ", el("b", null, event.name), ` ${event.arguments}`);
      box.insertBefore(chip, thinking);
    } else if (event.event === "toolResult") {
      const chip = el("div", event.isError ? "tool error" : "tool");
      chip.append("↳ ", el("b", null, event.name), ` → ${event.output}`);
      box.insertBefore(chip, thinking);
    } else if (event.event === "done") {
      thinking.remove();
      box.append(el("div", "meta", `${event.elapsedSecs.toFixed(1)} 秒 · ローカル推論`));
    }
    scrollToBottom();
  };

  try {
    await invoke("send_message", { message: text, onEvent: channel });
  } catch (error) {
    thinking.remove();
    box.append(el("div", "bubble error-text", String(error)));
  } finally {
    thinking.remove();
    busy = false;
    updateControls();
    input.focus();
    scrollToBottom();
  }
}

function autoGrow() {
  input.style.height = "auto";
  input.style.height = `${Math.min(input.scrollHeight, 180)}px`;
}

form.addEventListener("submit", (e) => {
  e.preventDefault();
  submit(input.value);
});

input.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    submit(input.value);
  }
});

input.addEventListener("input", () => {
  autoGrow();
  updateControls();
});

load.addEventListener("click", () => invoke("load_model"));

suggestions.forEach((b) => b.addEventListener("click", () => submit(b.textContent)));

reset.addEventListener("click", async () => {
  await invoke("reset_conversation");
  log.replaceChildren(empty);
  updateControls();
});

// イベント購読を先に張ってから現在の状態を聞く (読み込み完了を取りこぼさない)
listen("model-status", (e) => showStatus(e.payload));
invoke("model_status").then(showStatus);
