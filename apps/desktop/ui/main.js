// ポータル (機能の選択) とモデルの読み込み状態。各機能の画面は chat.js / watch.js / folder.js。
(() => {
  const statusEl = document.getElementById("status");
  const load = document.getElementById("load");
  const back = document.getElementById("back");
  const reset = document.getElementById("reset");
  const title = document.getElementById("view-title");
  const views = {
    home: { el: document.getElementById("view-home"), title: "Rig Local AI" },
    chat: { el: document.getElementById("view-chat"), title: "チャット", module: chat },
    watch: { el: document.getElementById("view-watch"), title: "Claude Code ウォッチャー", module: watch },
    folder: { el: document.getElementById("view-folder"), title: "フォルダ整理アシスタント", module: folder },
  };
  let current = "home";

  function show(name) {
    views[current].module?.hide?.();
    Object.entries(views).forEach(([key, view]) => (view.el.hidden = key !== name));
    current = name;
    title.textContent = views[name].title;
    back.hidden = name === "home";
    reset.hidden = name !== "chat";
    views[name].module?.show?.();
  }

  function showStatus(status) {
    statusEl.className = `status status-${status.state}`;
    load.hidden = status.state === "ready" || status.state === "loading";
    document.querySelector(".hint")?.toggleAttribute("hidden", status.state === "ready");
    statusEl.title = "";
    if (status.state === "notLoaded") {
      statusEl.textContent = "モデル未読み込み";
    } else if (status.state === "loading") {
      statusEl.textContent = "モデル読み込み中…";
    } else if (status.state === "ready") {
      statusEl.textContent = `準備完了 (読み込み ${status.loadSecs.toFixed(1)} 秒)`;
    } else {
      statusEl.textContent = "モデルを読み込めません";
      statusEl.title = status.message;
      load.textContent = "再試行";
      alert(status.message);
    }
    app.ready = status.state === "ready";
    app.notify();
  }

  document.querySelectorAll(".card[data-view]").forEach((card) =>
    card.addEventListener("click", () => show(card.dataset.view)),
  );
  back.addEventListener("click", () => show("home"));
  load.addEventListener("click", () => invoke("load_model"));

  // イベント購読を先に張ってから現在の状態を聞く (読み込み完了を取りこぼさない)
  listen("model-status", (e) => showStatus(e.payload));
  invoke("model_status").then(showStatus);
})();
