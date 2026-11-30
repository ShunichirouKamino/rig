// フォルダ整理アシスタント。scan_folder で候補を出し、analyze_folder で LLM に仕分けさせ、open_in_explorer で場所を開く。
// ファイルの削除はしない (人が手で行う)。
const folder = (() => {
  const pathInput = document.getElementById("folder-path");
  const scanButton = document.getElementById("folder-scan");
  const known = document.getElementById("folder-known");
  const summary = document.getElementById("folder-summary");
  const actions = document.getElementById("folder-actions");
  const analyze = document.getElementById("folder-analyze");
  const decide = document.getElementById("folder-decide");
  const output = document.getElementById("folder-output");
  const filters = document.getElementById("folder-filters");
  const list = document.getElementById("folder-list");
  let report = null;
  let filter = null;
  let scanning = false;

  function updateControls() {
    scanButton.disabled = scanning;
    analyze.disabled = app.generating || scanning || !report;
    decide.disabled = app.generating || scanning || !report;
  }

  async function scan() {
    const path = pathInput.value.trim();
    if (!path || scanning) return;
    scanning = true;
    updateControls();
    summary.hidden = false;
    summary.replaceChildren(el("div", "thinking", "走査しています"));
    list.replaceChildren();
    output.hidden = true;
    try {
      report = await invoke("scan_folder", { path });
      filter = null;
      renderSummary();
      renderList();
    } catch (error) {
      report = null;
      summary.replaceChildren(el("p", "error-text", String(error)));
    } finally {
      scanning = false;
      updateControls();
    }
  }

  function renderSummary() {
    const reclaim = report.candidates.reduce((n, c) => n + c.size, 0);
    summary.replaceChildren();
    const stats = el("div", "stats");
    const stat = (label, value) => {
      const box = el("div", "stat");
      box.append(el("span", "stat-value", value), el("span", "stat-label", label));
      stats.append(box);
    };
    stat("ファイル", report.totalFiles.toLocaleString());
    stat("合計サイズ", humanBytes(report.totalBytes));
    stat("候補", `${report.candidates.length} 件`);
    stat("候補の合計", humanBytes(reclaim));
    summary.append(stats);
    const dirs = report.topDirs.map(([d, b]) => `${d || "(直下)"} ${humanBytes(b)}`).join(" · ");
    summary.append(el("div", "meta", `大きいサブフォルダ: ${dirs}`));
    summary.append(
      el(
        "div",
        "meta",
        `${report.elapsedSecs.toFixed(1)} 秒で走査${report.truncated ? " (エントリが多すぎるため途中で打ち切り)" : ""}`,
      ),
    );
    actions.hidden = report.candidates.length === 0;

    const counts = new Map();
    report.candidates.forEach((c) => counts.set(c.categoryLabel, (counts.get(c.categoryLabel) || 0) + 1));
    filters.hidden = counts.size === 0;
    filters.replaceChildren();
    const chip = (label, value) => {
      const b = el("button", `filter ${filter === value ? "active" : ""}`, label);
      b.type = "button";
      b.addEventListener("click", () => {
        filter = value;
        renderSummary();
        renderList();
      });
      filters.append(b);
    };
    chip(`すべて (${report.candidates.length})`, null);
    counts.forEach((n, label) => chip(`${label} (${n})`, label));
  }

  function renderList() {
    const rows = report.candidates.filter((c) => !filter || c.categoryLabel === filter);
    if (rows.length === 0) {
      list.replaceChildren(el("p", "meta", "不要そうな候補は見つかりませんでした。"));
      return;
    }
    list.replaceChildren(...rows.map(row));
  }

  function row(c) {
    const item = el("div", "candidate");
    item.id = `cand-${c.id}`;
    item.append(el("span", "cand-id", `[${c.id}]`));
    const main = el("div", "cand-main");
    main.append(el("div", "cand-path", c.relative + (c.isDir ? "\\" : "")));
    main.append(el("div", "meta", `${c.categoryLabel} · ${c.reason}`));
    item.append(main);
    item.append(el("span", "cand-size", humanBytes(c.size)));
    item.append(el("span", "cand-age", c.ageDays != null ? `${c.ageDays} 日前` : "-"));
    const open = el("button", "ghost small", "場所を開く");
    open.type = "button";
    open.addEventListener("click", () => openPath(c.path));
    item.append(open);
    return item;
  }

  async function openPath(path) {
    try {
      await invoke("open_in_explorer", { path });
    } catch (error) {
      alert(String(error));
    }
  }

  // LLM 出力中の [番号] を押したら、その候補の行へ移動して強調する
  function focusCandidate(id) {
    if (filter) {
      filter = null;
      renderSummary();
      renderList();
    }
    const target = document.getElementById(`cand-${id}`);
    if (!target) return;
    target.scrollIntoView({ behavior: "smooth", block: "center" });
    target.classList.remove("flash");
    void target.offsetWidth;
    target.classList.add("flash");
  }

  async function loadKnownFolders() {
    const folders = await invoke("known_folders");
    known.replaceChildren(el("span", "toolbar-label", "よく使う場所:"));
    folders.forEach(([label, path]) => {
      const b = el("button", "filter", label);
      b.type = "button";
      b.title = path;
      b.addEventListener("click", () => {
        pathInput.value = path;
        scan();
      });
      known.append(b);
    });
  }

  document.getElementById("folder-browse").addEventListener("click", async () => {
    const picked = await window.__TAURI__.dialog.open({ directory: true, multiple: false });
    if (typeof picked === "string") {
      pathInput.value = picked;
      scan();
    }
  });
  scanButton.addEventListener("click", scan);
  pathInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.isComposing) scan();
  });
  const VERDICTS = [
    ["消す", "消してよさそう", "verdict-delete"],
    ["確認", "確認してから", "verdict-check"],
    ["残す", "残す方がよい", "verdict-keep"],
  ];

  // LLM の「[番号] 判定 理由」の行を解析して 3 つに仕分け、候補の各行にもバッジを付ける。
  // 形式から外れた行はそのまま「その他」に出す (小さいモデルは形式を崩すことがある)
  function renderVerdicts(body, text, done) {
    const verdicts = new Map();
    const others = [];
    let priority = [];
    for (const line of text.split("\n").map((l) => l.trim()).filter(Boolean)) {
      const m = line.match(/^[-*・]?\s*\[(\d+)\]\s*[:：]?\s*(消す|確認|残す)\s*[:：|｜-]?\s*(.*)$/);
      const p = line.match(/^優先\s*[:：]\s*(.*)$/);
      if (m) verdicts.set(Number(m[1]), { verdict: m[2], reason: m[3] });
      else if (p) priority = [...p[1].matchAll(/\[(\d+)\]/g)].map((x) => Number(x[1]));
      else others.push(line);
    }
    body.replaceChildren();
    for (const [key, label, cls] of VERDICTS) {
      const items = [...verdicts].filter(([, v]) => v.verdict === key);
      if (items.length === 0) continue;
      const section = el("div", `verdict-group ${cls}`);
      section.append(el("h4", null, `${label} (${items.length})`));
      const ul = el("ul");
      items.forEach(([id, v]) => {
        const c = report?.candidates.find((x) => x.id === id);
        const li = el("li");
        renderInline(li, `[${id}] `, focusCandidate);
        li.append(el("span", "verdict-path", c ? c.relative : "?"), ` — ${v.reason}`);
        ul.append(li);
      });
      section.append(ul);
      body.append(section);
    }
    if (priority.length > 0) {
      const p = el("p", "verdict-priority");
      renderInline(p, `空き容量を増やす優先順: ${priority.map((id) => `[${id}]`).join(" → ")}`, focusCandidate);
      body.append(p);
    }
    if (done && others.length > 0) {
      const p = el("details", "verdict-others");
      p.append(el("summary", null, `形式外の出力 (${others.length} 行)`), el("pre", null, others.join("\n")));
      body.append(p);
    }
    // 候補の行に判定バッジを付ける
    list.querySelectorAll(".verdict").forEach((b) => b.remove());
    verdicts.forEach((v, id) => {
      const row = document.getElementById(`cand-${id}`);
      const cls = VERDICTS.find(([key]) => key === v.verdict)[2];
      const badge = el("span", `verdict ${cls}`, v.verdict);
      badge.title = v.reason;
      row?.querySelector(".cand-main .meta")?.prepend(badge);
    });
  }

  analyze.addEventListener("click", () =>
    runInsight(output, "LLM による仕分け", "analyze_folder", {}, focusCandidate, renderVerdicts),
  );
  // 決定モデルは別プロセス (llama-server) で動くので、Qwen3-4B の読み込みを待たない
  decide.addEventListener("click", () =>
    runInsight(output, "決定モデル (d1-2B) による仕分け", "decide_folder", {}, focusCandidate, renderVerdicts, {
      needsModel: false,
      thinking: "決定モデルが判定しています",
    }),
  );
  app.listeners.push(updateControls);
  let initialized = false;

  return {
    show() {
      if (!initialized) {
        initialized = true;
        loadKnownFolders();
      }
      updateControls();
    },
  };
})();
