// 画面共通の部品。各画面 (chat.js / watch.js / folder.js) はこのファイルの関数と `app` の状態だけを使う。
const { invoke, Channel } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const app = {
  /** モデルが読み込み済みか */
  ready: false,
  /** LLM が生成中か (モデルは 1 つなので同時に 1 つだけ) */
  generating: false,
  /** 状態が変わったときに各画面がボタンの有効・無効を更新するための購読者 */
  listeners: [],
  notify() {
    this.listeners.forEach((fn) => fn());
  },
};

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined && text !== null) node.textContent = text;
  return node;
}

function humanBytes(bytes) {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${Math.round(bytes / 1024 ** 2)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${bytes} B`;
}

function timeAgo(value) {
  if (!value) return "-";
  const ms = typeof value === "number" ? value : Date.parse(value);
  if (Number.isNaN(ms)) return "-";
  const sec = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (sec < 60) return `${sec} 秒前`;
  if (sec < 3600) return `${Math.round(sec / 60)} 分前`;
  if (sec < 86400) return `${Math.round(sec / 3600)} 時間前`;
  return `${Math.round(sec / 86400)} 日前`;
}

// **強調** を太字にし、`[12]` のような番号参照を onRef で押せるリンクにする
function renderInline(target, text, onRef) {
  text.split(/(\*\*[^*]+\*\*|\[\d+\])/g).forEach((part) => {
    if (!part) return;
    if (part.startsWith("**") && part.endsWith("**") && part.length > 4) {
      target.append(el("strong", null, part.slice(2, -2)));
    } else if (onRef && /^\[\d+\]$/.test(part)) {
      const ref = el("button", "ref", part);
      ref.type = "button";
      ref.addEventListener("click", () => onRef(Number(part.slice(1, -1))));
      target.append(ref);
    } else {
      target.append(document.createTextNode(part));
    }
  });
}

// LLM の出力 (見出し・箇条書き程度の Markdown) を描画する
function renderMarkdown(target, text, onRef) {
  target.replaceChildren();
  let list = null;
  for (const raw of text.split("\n")) {
    const line = raw.trimEnd();
    const heading = line.match(/^#{1,6}\s+(.*)$/);
    const bullet = line.match(/^\s*(?:[-*・]|\d+[.)])\s+(.*)$/);
    if (heading) {
      list = null;
      const h = el("h4");
      renderInline(h, heading[1], onRef);
      target.append(h);
    } else if (bullet) {
      if (!list) {
        list = el("ul");
        target.append(list);
      }
      const li = el("li");
      renderInline(li, bullet[1], onRef);
      list.append(li);
    } else if (line.trim() === "") {
      list = null;
    } else {
      list = null;
      const p = el("p");
      renderInline(p, line, onRef);
      target.append(p);
    }
  }
}

/**
 * LLM の生成を流す command を呼び、結果を `output` に描画する。
 * `title` は出力欄の見出し、`onRef` は [番号] を押したときの処理、
 * `render(body, text, done)` を渡すと既定の Markdown 描画の代わりに使う。
 * `needsModel: false` は Qwen3-4B を使わない command (決定モデルなど)。`thinking` は生成中の表示。
 */
async function runInsight(output, title, command, args, onRef, render, options = {}) {
  const { needsModel = true, thinking: thinkingText = "ローカル LLM が読んでいます" } = options;
  if (needsModel && !app.ready) {
    output.hidden = false;
    output.replaceChildren(el("p", "error-text", "先に右上の「モデルを読み込む」を押してください。"));
    return;
  }
  if (app.generating) return;
  app.generating = true;
  app.notify();
  output.hidden = false;
  const head = el("div", "output-head");
  head.append(el("span", "output-title", title));
  const close = el("button", "ghost small", "閉じる");
  close.type = "button";
  close.addEventListener("click", () => (output.hidden = true));
  head.append(close);
  const body = el("div", "output-body");
  const thinking = el("div", "thinking", thinkingText);
  output.replaceChildren(head, body, thinking);
  output.scrollIntoView({ behavior: "smooth", block: "nearest" });

  let buffer = "";
  const draw = (done) =>
    render ? render(body, buffer.replace(/^\s+/, ""), done) : renderMarkdown(body, buffer.replace(/^\s+/, ""), onRef);
  const channel = new Channel();
  channel.onmessage = (event) => {
    if (event.event === "text") {
      buffer += event.text;
      draw(false);
    } else if (event.event === "done") {
      draw(true);
      thinking.remove();
      output.append(el("div", "meta", `${event.elapsedSecs.toFixed(1)} 秒 · ローカル推論`));
    }
  };
  try {
    await invoke(command, { ...args, onEvent: channel });
  } catch (error) {
    body.append(el("p", "error-text", String(error)));
  } finally {
    thinking.remove();
    app.generating = false;
    app.notify();
  }
}
