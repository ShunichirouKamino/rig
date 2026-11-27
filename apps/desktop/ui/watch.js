// Claude Code ウォッチャー。claude_sessions で一覧を取り、claude_insight で LLM に読み解かせる。
const watch = (() => {
  const list = document.getElementById("watch-list");
  const output = document.getElementById("watch-output");
  const updated = document.getElementById("watch-updated");
  const auto = document.getElementById("watch-auto");
  const showEnded = document.getElementById("watch-ended");
  const insightButtons = [...document.querySelectorAll("#view-watch [data-insight]")];
  let timer = null;
  let visible = false;
  let sessions = [];

  const INSIGHT_TITLES = {
    summary: "作業サマリ",
    blockers: "詰まり検出",
    report: "日報ドラフト",
    next: "次の指示の提案",
  };

  function updateControls() {
    const disabled = app.generating;
    insightButtons.forEach((b) => (b.disabled = disabled));
    list.querySelectorAll("button.llm").forEach((b) => (b.disabled = disabled));
  }

  async function refresh() {
    try {
      sessions = await invoke("claude_sessions");
      render();
      updated.textContent = `更新: ${new Date().toLocaleTimeString()}`;
    } catch (error) {
      list.replaceChildren(el("p", "error-text", String(error)));
    }
  }

  function render() {
    const shown = sessions.filter((s) => s.alive || showEnded.checked);
    if (shown.length === 0) {
      list.replaceChildren(el("p", "meta", "実行中の Claude Code セッションはありません。"));
      return;
    }
    list.replaceChildren(...shown.map(card));
    updateControls();
  }

  function card(s) {
    const root = el("article", `session ${s.alive ? "" : "ended"}`);
    const head = el("div", "session-head");
    const badge = el("span", `badge badge-${s.alive ? s.status : "ended"}`, s.alive ? s.status : "終了");
    head.append(badge, el("span", "session-name", s.name || s.sessionId.slice(0, 8)));
    head.append(el("span", "meta", `PID ${s.pid}${s.memoryMb != null ? ` · ${s.memoryMb} MB` : ""}`));
    const next = el("button", "llm small", "次の指示を提案");
    next.type = "button";
    next.addEventListener("click", () =>
      runInsight(output, `次の指示の提案 — ${s.name}`, "claude_insight", { kind: "next", pid: s.pid }),
    );
    head.append(next);
    root.append(head);

    if (s.title) root.append(el("div", "session-title", s.title));
    const rows = el("dl", "session-rows");
    const row = (label, value) => {
      if (!value) return;
      rows.append(el("dt", null, label), el("dd", null, value));
    };
    row("作業フォルダ", s.cwd);
    row("最後の指示", s.lastPrompt);
    row("最後の返答", s.lastAssistant);
    row(
      "活動",
      `最終 ${timeAgo(s.lastActivity || s.updatedAt)} · 直近の記録内のツール呼び出し ${s.toolCount} 回 (エラー ${s.toolErrors}) · サブエージェント ${s.subagentsTotal} (稼働中 ${s.subagentsActive})`,
    );
    root.append(rows);

    if (s.recentTools.length > 0) {
      const tools = el("div", "chips");
      s.recentTools.forEach((t) => {
        const chip = el("span", `chip ${t.isError ? "error" : ""}`);
        chip.append(el("b", null, t.name));
        if (t.detail) chip.append(` ${t.detail}`);
        chip.title = `${t.at}${t.isError ? " (エラー)" : ""}`;
        tools.append(chip);
      });
      root.append(tools);
    }
    if (!s.transcriptFound) root.append(el("div", "meta", "会話の記録が見つかりません"));
    return root;
  }

  function schedule() {
    clearInterval(timer);
    timer = visible && auto.checked ? setInterval(refresh, 10_000) : null;
  }

  document.getElementById("watch-refresh").addEventListener("click", refresh);
  auto.addEventListener("change", schedule);
  showEnded.addEventListener("change", render);
  insightButtons.forEach((b) =>
    b.addEventListener("click", () =>
      runInsight(output, INSIGHT_TITLES[b.dataset.insight], "claude_insight", { kind: b.dataset.insight, pid: null }),
    ),
  );
  app.listeners.push(updateControls);

  return {
    show() {
      visible = true;
      refresh();
      schedule();
    },
    hide() {
      visible = false;
      schedule();
    },
  };
})();
