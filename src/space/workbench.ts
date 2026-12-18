// An editor-shaped view of the quality findings: crates and files on the
// left, the chosen file with per-function figures in the middle, and the
// findings as a problem list below. The 3D map stays one click away.
function pionWorkbench() {
  const root = byId("workbench", "div");
  const activity = [...document.querySelectorAll<HTMLButtonElement>("#activity button[data-mode]")];
  const tree = byId("wb-tree", "div");
  const tab = byId("wb-tab", "div");
  const summary = byId("wb-summary", "div");
  const code = byId("wb-code", "div");
  const filters = byId("wb-filters", "div");
  const problems = byId("wb-problems", "div");
  const status = byId("wb-status", "footer");

  type Mode = "quality" | "structure";
  function setMode(mode: Mode) {
    root.hidden = mode !== "quality";
    for (const button of activity) button.setAttribute("aria-pressed", String(button.dataset.mode === mode));
  }
  for (const button of activity) button.onclick = () => setMode(button.dataset.mode as Mode);

  const findings = insights?.quality.findings;
  if (!insights || !findings) {
    setMode("structure");
    const quality = activity.find((button) => button.dataset.mode === "quality");
    if (quality) quality.title = "品質の判定には SCIP 索引で作った最新のレポートが必要です";
    return;
  }
  const { quality, symbols, history } = insights;
  const { profiles } = quality.design;
  const modules = quality.design.modules.filter((m) => !isTestPath(m.path));
  const moduleByPath = new Map(modules.map((m) => [m.path, m]));
  const changes = new Map(insights.files.map((f) => [f.path, f.changes ?? 0]));
  const edited = new Set(changed_rust_paths);
  const byPath = new Map<string, Findings["items"]>();
  for (const item of findings.items) byPath.set(item.path, [...(byPath.get(item.path) ?? []), item]);

  // Keep in step with findings::is_test_path in Rust.
  function isTestPath(path: string) {
    const parts = path.split("/");
    const stem = parts.pop()!.replace(/[.]rs$/, "");
    return (
      parts.some((dir) => ["tests", "test", "benches", "examples", "fixtures", "test_support"].includes(dir)) ||
      ["tests", "test", "test_support", "stubs", "fixtures"].includes(stem) ||
      /_tests?$/.test(stem)
    );
  }
  function element<K extends keyof HTMLElementTagNameMap>(tag: K, text?: string | number, className?: string) {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = String(text);
    if (className) node.className = className;
    return node;
  }
  const number = (value: number) => value.toLocaleString("ja-JP");
  const functionsOf = (m: DesignModule) => m.components.flat();
  const complexities = modules.map((m) => m.complexity).sort((a, b) => b - a);
  const rank = (m: DesignModule) => Math.max(1, Math.ceil((100 * (complexities.indexOf(m.complexity) + 1)) / modules.length));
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

  // Explorer: crates by total complexity, then their files.
  const crates = new Map<string, DesignModule[]>();
  for (const m of modules) crates.set(m.package, [...(crates.get(m.package) ?? []), m]);
  const total = (files: DesignModule[]) => files.reduce((sum, m) => sum + m.complexity, 0);
  const crateOrder = [...crates].sort(([, a], [, b]) => total(b) - total(a));
  const largest = Math.max(1, ...crateOrder.map(([, files]) => total(files)));
  const all = Math.max(1, total(modules));
  const open = new Set<string>();
  let current: string | null = null;
  function badge(text: string | number, level: string) {
    return element("span", text, "wb-badge wb-" + level);
  }
  function fileRow(m: DesignModule) {
    const row = element("button", undefined, "wb-file");
    row.type = "button";
    row.dataset.path = m.path;
    row.setAttribute("aria-current", String(m.path === current));
    const name = m.path.split("/").slice(-2).join("/");
    row.append(element("span", name, "wb-name"));
    row.title = m.path;
    if (edited.has(m.path)) row.append(badge("変更", "edited"));
    const found = byPath.get(m.path);
    if (found) row.append(badge(found.length, kinds[found[0].kind].level));
    row.onclick = () => show(m.path);
    return row;
  }
  function renderTree() {
    tree.replaceChildren();
    for (const [name, files] of crateOrder) {
      // Findings first, then edited files, each by complexity.
      const flagged = files
        .filter((m) => byPath.has(m.path) || edited.has(m.path))
        .sort((a, b) => Number(byPath.has(b.path)) - Number(byPath.has(a.path)) || b.complexity - a.complexity);
      const head = element("button", undefined, "wb-crate");
      head.type = "button";
      head.setAttribute("aria-expanded", String(open.has(name)));
      const bar = element("span", undefined, "wb-bar");
      bar.style.width = Math.max(2, (56 * total(files)) / largest) + "px";
      bar.title = "複雑さの合計 " + number(total(files)) + "（全体の " + Math.round((100 * total(files)) / all) + "%）";
      head.append(element("span", open.has(name) ? "▾" : "▸", "wb-chevron"), element("span", name, "wb-name"), bar);
      const count = files.reduce((n, m) => n + (byPath.get(m.path)?.length ?? 0), 0);
      if (count) head.append(badge(count, "count"));
      head.onclick = () => {
        if (open.has(name)) open.delete(name);
        else open.add(name);
        renderTree();
      };
      tree.append(head);
      if (!open.has(name)) continue;
      // Findings and edits first, then the most complex of the rest.
      const rest = files
        .filter((m) => !flagged.includes(m))
        .sort((a, b) => b.complexity - a.complexity)
        .slice(0, Math.max(0, 12 - flagged.length));
      for (const m of [...flagged, ...rest]) tree.append(fileRow(m));
      if (flagged.length + rest.length < files.length)
        tree.append(element("small", "ほか " + (files.length - flagged.length - rest.length) + " ファイル", "wb-more"));
    }
  }

  // Editor: the verdict for the file, then its source with per-function lenses.
  function sourceText(path: string) {
    for (const [index, node] of nodes.entries()) {
      const directory = node.path.replace(/Cargo[.]toml$/, "");
      if (!path.startsWith(directory)) continue;
      const file = path.slice(directory.length);
      const text = sourcePayload[index]?.[file];
      if (text !== undefined) return { text, runs: highlightRuns(sourceHighlights[index]?.[file] ?? "") };
    }
    return undefined;
  }
  function lens(id: SymbolId) {
    const profile = profiles[id];
    const callers = symbols[id].dependents.length;
    const parts = ["分岐 " + profile.complexity, "呼び出し元 " + callers, profile.tests ? "テスト " + profile.tests : "テストなし"];
    const line = element("div", parts.join(" · "), "wb-lens");
    if (!profile.tests) line.classList.add("wb-untested");
    return line;
  }
  function show(path: string) {
    const m = moduleByPath.get(path);
    if (!m) return;
    current = path;
    open.add(m.package);
    renderTree();
    for (const row of problems.querySelectorAll<HTMLElement>("[data-path]"))
      row.setAttribute("aria-current", String(row.dataset.path === path));
    tab.textContent = path;
    summary.replaceChildren();
    for (const item of byPath.get(path) ?? []) {
      const kind = kinds[item.kind];
      const block = element("div", undefined, "wb-verdict");
      block.append(badge(kind.label, kind.level), element("p", kind.why(m)), element("p", "次にやること：" + kind.next, "wb-next"));
      summary.append(block);
    }
    if (!byPath.has(path)) summary.append(element("p", "どの判定にも当たりません。", "wb-next"));
    const facts = [
      "関数 " + functionsOf(m).length,
      "分岐の合計 " + number(m.complexity) + "（上位 " + rank(m) + "%）",
      ...(history ? ["変更 " + number(changes.get(path) ?? 0) + " 回"] : []),
      "影響ファイル " + number(m.impact),
      "依存元 " + m.incoming + " · 依存先 " + m.outgoing,
      "テストのない関数 " + m.untested,
      ...(m.cohesion_percent == null ? [] : ["凝集度 " + m.cohesion_percent + "%"]),
    ];
    summary.append(element("p", facts.join(" · "), "wb-facts"));
    renderCode(m);
  }
  function renderCode(m: DesignModule) {
    code.replaceChildren();
    const starts = new Map<number, SymbolId>();
    for (const id of functionsOf(m)) {
      const line = symbols[id].site?.line;
      if (line && profiles[id]) starts.set(line, id);
    }
    const hottest = [...starts.values()].sort((a, b) => profiles[b].complexity - profiles[a].complexity)[0];
    const source = sourceText(m.path);
    if (source === undefined) {
      for (const [line, id] of [...starts].sort(([a], [b]) => a - b)) {
        const row = element("div", undefined, "wb-line");
        row.append(element("span", line, "wb-no"), element("code", symbols[id].name.split("::").pop()));
        code.append(lens(id), row);
      }
      if (!starts.size) code.append(element("p", "ソースは収録されていません。", "wb-next"));
      return;
    }
    let target: HTMLElement | null = null;
    const { text, runs } = source;
    const cursor = { run: 0 };
    let offset = 0;
    for (const [index, line] of text.split("\n").entries()) {
      const id = starts.get(index + 1);
      if (id !== undefined) {
        const marker = lens(id);
        if (id === hottest) target = marker;
        code.append(marker);
      }
      const row = element("div", undefined, "wb-line");
      row.append(element("span", index + 1, "wb-no"), codeLine(text, offset, offset + line.length, runs, cursor));
      code.append(row);
      offset += line.length + 1;
    }
    code.scrollTop = target ? Math.max(0, target.offsetTop - code.offsetTop - 24) : 0;
  }

  // Problems: one row per finding, filtered by kind.
  let filter: FindingKind | "" = "";
  function renderProblems() {
    filters.replaceChildren();
    for (const kind of ["", ...order] as const) {
      const count = kind ? findings!.items.filter((f) => f.kind === kind).length : findings!.items.length;
      const chip = element("button", (kind ? kinds[kind].label : "すべて") + " " + count, "wb-chip");
      chip.type = "button";
      chip.setAttribute("aria-pressed", String(filter === kind));
      chip.onclick = () => {
        filter = kind;
        renderProblems();
      };
      filters.append(chip);
    }
    problems.replaceChildren();
    for (const item of findings!.items) {
      if (filter && item.kind !== filter) continue;
      const m = moduleByPath.get(item.path);
      if (!m) continue;
      const kind = kinds[item.kind];
      const row = element("button", undefined, "wb-problem");
      row.type = "button";
      row.dataset.path = item.path;
      row.setAttribute("aria-current", String(item.path === current));
      row.append(element("span", "", "wb-dot wb-" + kind.level), element("span", kind.label, "wb-kind"));
      const detail = element("span", undefined, "wb-detail");
      detail.append(element("code", item.path), " " + kind.why(m));
      row.append(detail);
      if (edited.has(item.path)) row.append(badge("変更", "edited"));
      row.onclick = () => show(item.path);
      problems.append(row);
    }
    if (!problems.childElementCount) problems.append(element("p", "該当するファイルはありません。", "wb-next"));
  }

  const t = findings.thresholds;
  status.textContent = [
    number(findings.files) + " ファイルを判定（テスト " + number(findings.tests) + " ファイルを除く）",
    findings.history ? span + "の変更回数を使用" : "変更回数は未計測（--history で指定）",
    "基準：上位5% · 分岐 " + t.complexity + " 以上 · 変更 " + t.changes + " 回以上 · 影響 " + t.impact + " ファイル以上 · 依存元 " + t.incoming + " 以上",
  ].join("　｜　");
  renderProblems();
  const first = findings.items[0]?.path ?? [...modules].sort((a, b) => b.complexity - a.complexity)[0]?.path;
  // Lay the view out before scrolling the source to its busiest function.
  setMode("quality");
  renderTree();
  if (first) show(first);
}
