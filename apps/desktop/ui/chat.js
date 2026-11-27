// チャット画面。send_message / reset_conversation を呼ぶ。推論・ツール実行はすべて Rust 側で行う。
const chat = (() => {
  const log = document.getElementById("log");
  const empty = document.getElementById("empty");
  const input = document.getElementById("input");
  const send = document.getElementById("send");
  const form = document.getElementById("composer");
  const reset = document.getElementById("reset");
  const suggestions = [...document.querySelectorAll(".suggestion")];

  function updateControls() {
    const enabled = app.ready && !app.generating;
    input.disabled = !enabled;
    send.disabled = !enabled || input.value.trim() === "";
    reset.disabled = app.generating;
    suggestions.forEach((b) => (b.disabled = !enabled));
  }

  function scrollToBottom() {
    log.scrollTop = log.scrollHeight;
  }

  function autoGrow() {
    input.style.height = "auto";
    input.style.height = `${Math.min(input.scrollHeight, 180)}px`;
  }

  async function submit(text) {
    if (!app.ready || app.generating || !text.trim()) return;
    app.generating = true;
    app.notify();
    input.value = "";
    autoGrow();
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
        bubble.replaceChildren();
        renderInline(bubble, buffer.replace(/^\s+/, ""));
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
      box.append(el("div", "bubble error-text", String(error)));
    } finally {
      thinking.remove();
      app.generating = false;
      app.notify();
      input.focus();
      scrollToBottom();
    }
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
  suggestions.forEach((b) => b.addEventListener("click", () => submit(b.textContent)));
  reset.addEventListener("click", async () => {
    await invoke("reset_conversation");
    log.replaceChildren(empty);
    updateControls();
  });
  app.listeners.push(updateControls);

  return {
    show() {
      updateControls();
      if (app.ready) input.focus();
    },
  };
})();
