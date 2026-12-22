// Quality findings share the source editor and file selection with the map.
function highlightProblem() {
  const path = openPanel === "source" ? sourceUI["source-path"].textContent : null;
  for (const row of document.querySelectorAll<HTMLElement>("#wb-problems [data-path]"))
    row.setAttribute("aria-current", String(row.dataset.path === path));
}

function pionWorkbench() {
  const findings = insights?.quality.findings;
  if (!insights || !findings) return;
  const { items } = findings;
  const filters = byId("wb-filters", "div");
  const problems = byId("wb-problems", "div");
  const panel = byId("problems-panel", "section");
  const toggle = byId("toggle-problems", "button");
  const { history } = insights;
  const changes = new Map(insights.files.map((f) => [f.path, f.changes ?? 0]));
  const edited = new Set(changed_rust_paths);

  function element<K extends keyof HTMLElementTagNameMap>(tag: K, text?: string | number, className?: string) {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = String(text);
    if (className) node.className = className;
    return node;
  }
  const number = (value: number) => value.toLocaleString("ja-JP");
  const functionsOf = (m: DesignModule) => m.components.flat();
  const span = history ? "直近 " + number(history.inspected) + " コミット" : "";

  const kinds: Record<FindingKind, { label: string; level: "danger" | "warning" | "advice"; why: (m: DesignModule) => string; next: string }> = {
    unguarded: {
      label: "壊しても気づけない",
      level: "danger",
      why: (m) =>
        number(m.impact) + (m.truncated ? " 以上" : "") + " ファイルに影響が届く。テストのない関数が " + number(m.untested) + " 個ある。",
      next: "呼び出し元の多い関数からテストを足す",
    },
    changed_and_complex: {
      label: "よく変更するのに複雑",
      level: "warning",
      why: (m) =>
        "分岐の合計 " + number(m.complexity) + "。" + span + "で " + number(changes.get(m.path) ?? 0) + " 回変更されている。",
      next: "分岐の多い関数を分け、よく変わる部分からテストを足す",
    },
    cascading: {
      label: "変更が連鎖しやすい",
      level: "warning",
      why: (m) =>
        number(m.incoming) + " ファイルから使われ、自身も " + number(m.outgoing) + " ファイルに依存している。",
      next: "依存先を減らすか、責務ごとに境界を分ける",
    },
    scattered: {
      label: "無関係な処理が同居（参考）",
      level: "advice",
      why: (m) =>
        functionsOf(m).length +
        " 個の関数が " +
        m.components.length +
        " のまとまりに分かれ、互いに呼び合っていない。独立したクエリを並べるリポジトリなら問題ない。",
      next: "まとまりごとにファイルを分けられるか確かめる",
    },
  };
  const order = Object.keys(kinds) as FindingKind[];

  let filter: FindingKind | "" = "";
  function renderProblems() {
    for (const chip of filters.querySelectorAll("button"))
      chip.setAttribute("aria-pressed", String(chip.dataset.kind === filter));
    problems.replaceChildren();
    for (const item of items) {
      if (filter && item.kind !== filter) continue;
      const module = sourceModules.get(item.path);
      if (!module) continue;
      const kind = kinds[item.kind];
      const row = element("button", undefined, "wb-problem");
      row.type = "button";
      row.dataset.path = item.path;
      row.append(element("span", "", "wb-dot wb-" + kind.level), element("span", kind.label, "wb-kind"));
      const detail = element("span", undefined, "wb-detail");
      detail.append(element("code", item.path), " " + kind.why(module));
      row.title = detail.textContent + " " + kind.next;
      row.append(detail);
      if (edited.has(item.path)) row.append(element("span", "変更", "wb-badge"));
      const id = fileIds.get(item.path);
      if (id === undefined) row.disabled = true;
      else row.onclick = () => {
        jumpToReference(fileLocation(id));
        sourceUI["source-lines"].focus({ preventScroll: true });
      };
      problems.append(row);
    }
    if (!problems.childElementCount) problems.append(element("p", "該当するファイルはありません。"));
    highlightProblem();
  }

  for (const kind of ["", ...order] as const) {
    const count = kind ? items.filter((f) => f.kind === kind).length : items.length;
    const chip = element("button", (kind ? kinds[kind].label : "すべて") + " " + count, "wb-chip");
    chip.type = "button";
    chip.dataset.kind = kind;
    chip.onclick = () => {
      filter = kind;
      renderProblems();
    };
    filters.append(chip);
  }
  const t = findings.thresholds;
  const status = byId("problem-stats", "div");
  status.title = status.textContent = [
    number(findings.files) + " ファイルを判定（テスト " + number(findings.tests) + " ファイルを除く）",
    findings.history ? span + "の変更回数を使用" : "変更回数は未計測（--history で指定）",
    "基準：上位5% · 分岐 " + t.complexity + " 以上 · 変更 " + t.changes + " 回以上 · 影響 " + t.impact + " ファイル以上 · 依存元 " + t.incoming + " 以上",
  ].join("  ·  ");
  toggle.hidden = false;
  toggle.setAttribute("aria-label", "問題 " + number(items.length) + " 件");
  if (items.length) toggle.append(element("span", items.length > 99 ? "99+" : items.length, "act-badge"));
  toggle.onclick = () => {
    panel.hidden = !panel.hidden;
    toggle.setAttribute("aria-expanded", String(!panel.hidden));
    if (!panel.hidden) {
      if (compact.matches) setExplorer(false);
      if (!problems.childElementCount) renderProblems();
    }
  };
  byId("close-problems", "button").onclick = () => {
    toggle.click();
    toggle.focus();
  };
  document.addEventListener("keydown", (event) => {
    if (event.isComposing || byId("insights", "dialog").open || event.altKey || event.shiftKey) return;
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "j") {
      event.preventDefault();
      toggle.click();
    }
  });
}
