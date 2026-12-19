// An editor-shaped view of the quality findings, laid out as an editor window:
// an activity bar and the crates on the left, editor tabs on top, the
// findings as a problem panel below and a status bar at the foot. The 3D map
// and the design review are editor tabs beside the files, so every view fills
// the same editor area. The page scripts run as one, so state lives in the DOM
// rather than in globals that map.ts would reach before they are declared.
type ViewTab = "structure" | "review" | "file";
function selectView(view: ViewTab, path?: string) {
  const strip = byId("tabs", "div");
  strip.dataset.view = view;
  const editor = document.querySelector<HTMLElement>(".wb-editor");
  if (editor) editor.hidden = view !== "file";
  const review = byId("insights", "dialog");
  if (view === "review") {
    if (!review.open) review.show();
  } else if (review.open) review.close();
  for (const tab of strip.querySelectorAll<HTMLElement>("[role=tab]")) {
    const selected = tab.dataset.mode === view && (view !== "file" || tab.dataset.path === path);
    tab.setAttribute("aria-selected", String(selected));
    tab.tabIndex = selected ? 0 : -1;
    if (selected) tab.scrollIntoView({ block: "nearest", inline: "nearest" });
  }
}

function pionWorkbench() {
  const strip = byId("tabs", "div");
  const tree = byId("wb-tree", "div");
  const crumbs = byId("wb-crumbs", "nav");
  const summary = byId("wb-summary", "div");
  const code = byId("wb-code", "div");
  const filters = byId("wb-filters", "div");
  const problems = byId("wb-problems", "div");
  const status = byId("wb-status", "footer");

  // The design review tab opens through pionInsights, which picks its first view.
  const structure = required(strip.querySelector<HTMLElement>("[data-mode=structure]"), "structure tab");
  structure.onclick = () => selectView("structure");
  // Leaving the review for the source or the map lands on the map's tab.
  byId("insights", "dialog").addEventListener("close", () => {
    if (strip.dataset.view === "review") selectView("structure");
  });

  const findings = insights?.quality.findings;
  if (!insights || !findings) {
    // Without findings there is nothing for the explorer or the panel to show.
    document.documentElement.classList.add("no-quality");
    selectView("structure");
    return;
  }
  byId("workbench", "div").hidden = false;
  panelToggles();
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
  // Line icons drawn on a 16px grid, in the style of the editor's own.
  const icons = {
    chevron: "M6 3.5 10.5 8 6 12.5",
    close: "M4.5 4.5l7 7M11.5 4.5l-7 7",
    rust: "M8 2.5v1.6M8 11.9v1.6M2.5 8h1.6M11.9 8h1.6M4.1 4.1l1.1 1.1M10.8 10.8l1.1 1.1M4.1 11.9l1.1-1.1M10.8 5.2l1.1-1.1M8 4.6a3.4 3.4 0 1 0 0 6.8 3.4 3.4 0 0 0 0-6.8zM6.9 9.9V6.3h1.6a1 1 0 0 1 0 2H6.9M8.4 8.3l1.2 1.6",
    warning: "M8 2.5 14 13H2zM8 6.5v3M8 11.2v.3",
  };
  function icon(name: keyof typeof icons, className: string) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("class", "icon " + className);
    const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
    path.setAttribute("d", icons[name]);
    svg.append(path);
    return svg;
  }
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
  // Each crate's files as a directory tree from the crate's own directory.
  type Folder = { name: string; path: string; folders: Map<string, Folder>; files: DesignModule[]; found: number };
  const folders = new Map<string, Folder>();
  function folderOf(name: string, files: DesignModule[]) {
    let root = folders.get(name);
    if (root) return root;
    const manifest = nodes.find((node) => node.name === name)?.path;
    const base = manifest?.replace(/Cargo[.]toml$/, "") ?? "";
    root = { name, path: name, folders: new Map(), files: [], found: 0 };
    for (const m of files) {
      const found = byPath.get(m.path)?.length ?? 0;
      const parts = (m.path.startsWith(base) ? m.path.slice(base.length) : m.path).split("/").slice(0, -1);
      let folder = root;
      folder.found += found;
      for (const part of parts) {
        let next = folder.folders.get(part);
        if (!next) folder.folders.set(part, (next = { name: part, path: folder.path + "/" + part, folders: new Map(), files: [], found: 0 }));
        folder = next;
        folder.found += found;
      }
      folder.files.push(m);
    }
    folders.set(name, root);
    return root;
  }
  // The folders on the way to a file, so that showing it can open them.
  function ancestors(m: DesignModule) {
    const result: string[] = [];
    const visit = (folder: Folder): boolean => {
      if (folder.files.includes(m)) return true;
      for (const child of folder.folders.values())
        if (visit(child)) return result.push(child.path), true;
      return false;
    };
    visit(folderOf(m.package, crates.get(m.package) ?? []));
    return result;
  }
  const indent = (row: HTMLElement, depth: number) => row.style.setProperty("--depth", String(depth));
  function fileRow(m: DesignModule, depth: number) {
    const row = element("button", undefined, "wb-file");
    row.type = "button";
    row.dataset.path = m.path;
    row.setAttribute("aria-current", String(m.path === current));
    indent(row, depth);
    row.append(icon("rust", "file-icon"), element("span", m.path.split("/").pop(), "wb-name"));
    row.title = m.path;
    if (edited.has(m.path)) row.append(badge("変更", "edited"));
    const found = byPath.get(m.path);
    if (found) row.append(badge(found.length, kinds[found[0].kind].level));
    row.onclick = () => show(m.path);
    row.ondblclick = () => show(m.path, true);
    return row;
  }
  function toggle(key: string) {
    if (open.has(key)) open.delete(key);
    else open.add(key);
    renderTree();
  }
  const byName = (a: { name: string }, b: { name: string }) => a.name.localeCompare(b.name);
  // Folders first, then files, by name. A folder holding only one folder is
  // shown merged with it, as editors compact such chains.
  function renderFolder(folder: Folder, depth: number) {
    for (let child of [...folder.folders.values()].sort(byName)) {
      let label = child.name;
      while (!child.files.length && child.folders.size === 1) {
        child = [...child.folders.values()][0];
        label += "/" + child.name;
      }
      const key = child.path;
      const row = element("button", undefined, "wb-dir");
      row.type = "button";
      row.setAttribute("aria-expanded", String(open.has(key)));
      indent(row, depth);
      row.append(icon("chevron", "wb-chevron"), element("span", label, "wb-name"));
      if (child.found) row.append(badge(child.found, "count"));
      row.onclick = () => toggle(key);
      tree.append(row);
      if (open.has(key)) renderFolder(child, depth + 1);
    }
    const files = [...folder.files].sort((a, b) => a.path.localeCompare(b.path));
    for (const m of files) tree.append(fileRow(m, depth));
  }
  function renderTree() {
    tree.replaceChildren();
    for (const [name, files] of crateOrder) {
      const root = folderOf(name, files);
      const head = element("button", undefined, "wb-crate");
      head.type = "button";
      head.setAttribute("aria-expanded", String(open.has(name)));
      const bar = element("span", undefined, "wb-bar");
      bar.style.width = Math.max(2, (56 * total(files)) / largest) + "px";
      bar.title = "複雑さの合計 " + number(total(files)) + "（全体の " + Math.round((100 * total(files)) / all) + "%）";
      head.append(icon("chevron", "wb-chevron"), element("span", name, "wb-name"), bar);
      if (root.found) head.append(badge(root.found, "count"));
      head.onclick = () => toggle(name);
      tree.append(head);
      if (open.has(name)) renderFolder(root, 1);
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
  // Files open in one preview tab, as in an editor, until kept by a double click.
  function fileTab(path: string, keep: boolean) {
    let tab = [...strip.querySelectorAll<HTMLElement>("[data-mode=file]")].find((t) => t.dataset.path === path);
    if (!tab) {
      const opened = element("div", undefined, "tab-preview");
      opened.setAttribute("role", "tab");
      opened.dataset.mode = "file";
      opened.dataset.path = opened.title = path;
      const close = element("span", undefined, "tab-close");
      close.append(icon("close", "tab-close-icon"));
      close.setAttribute("role", "button");
      close.setAttribute("aria-label", "閉じる");
      close.onclick = (event) => {
        event.stopPropagation();
        closeTab(opened);
      };
      opened.append(icon("rust", "file-icon"), element("span", path.split("/").pop(), "tab-name"), close);
      opened.onclick = () => show(path);
      opened.ondblclick = () => opened.classList.remove("tab-preview");
      opened.onauxclick = (event) => {
        if (event.button === 1) closeTab(opened);
      };
      opened.onkeydown = (event) => {
        if (event.key === "Enter" || event.key === " ") show(path);
      };
      const preview = strip.querySelector(".tab-preview");
      if (preview) preview.replaceWith(opened);
      else strip.append(opened);
      tab = opened;
    }
    if (keep) tab.classList.remove("tab-preview");
  }
  function closeTab(tab: HTMLElement) {
    const selected = tab.getAttribute("aria-selected") === "true";
    const next = (tab.nextElementSibling ?? tab.previousElementSibling) as HTMLElement | null;
    tab.remove();
    if (selected) (next ?? structure).click();
  }
  function panelToggles() {
    const root = document.documentElement;
    const toggles = { b: byId("toggle-explorer", "button"), j: byId("toggle-problems", "button") };
    const flip = (button: HTMLButtonElement, hidden: string) => () =>
      button.setAttribute("aria-pressed", String(!root.classList.toggle(hidden)));
    toggles.b.onclick = flip(toggles.b, "no-side");
    toggles.j.onclick = flip(toggles.j, "no-panel");
    addEventListener("keydown", (event) => {
      const button = toggles[event.key.toLowerCase() as keyof typeof toggles];
      if (!button || !(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey) return;
      event.preventDefault();
      button.click();
    });
  }
  function show(path: string, keep = false) {
    const m = moduleByPath.get(path);
    if (!m) return;
    current = path;
    open.add(m.package);
    for (const key of ancestors(m)) open.add(key);
    fileTab(path, keep);
    selectView("file", path);
    renderTree();
    tree.querySelector<HTMLElement>(".wb-file[aria-current=true]")?.scrollIntoView({ block: "nearest" });
    for (const row of problems.querySelectorAll<HTMLElement>("[data-path]"))
      row.setAttribute("aria-current", String(row.dataset.path === path));
    crumbs.replaceChildren();
    const parts = path.split("/");
    for (const [index, part] of parts.entries()) {
      if (index) crumbs.append(icon("chevron", "wb-crumb-sep"));
      if (index === parts.length - 1) crumbs.append(icon("rust", "file-icon"));
      crumbs.append(element("span", part, "wb-crumb"));
    }
    crumbs.dataset.path = path;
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
      row.ondblclick = () => show(item.path, true);
      problems.append(row);
    }
    if (!problems.childElementCount) problems.append(element("p", "該当するファイルはありません。", "wb-next"));
  }

  const t = findings.thresholds;
  const warnings = element("span", number(findings.items.length), "wb-status-count");
  warnings.prepend(icon("warning", "wb-status-icon"));
  warnings.title = "品質の指摘";
  const count = element("span", findings.items.length > 99 ? "99+" : findings.items.length, "act-badge");
  count.setAttribute("aria-hidden", "true");
  byId("toggle-problems", "button").append(count);
  status.replaceChildren(
    warnings,
    ...[
      number(findings.files) + " ファイルを判定（テスト " + number(findings.tests) + " ファイルを除く）",
      findings.history ? span + "の変更回数を使用" : "変更回数は未計測（--history で指定）",
      "基準：上位5% · 分岐 " + t.complexity + " 以上 · 変更 " + t.changes + " 回以上 · 影響 " + t.impact + " ファイル以上 · 依存元 " + t.incoming + " 以上",
    ].map((text) => element("span", text))
  );
  renderProblems();
  const first = findings.items[0]?.path ?? [...modules].sort((a, b) => b.complexity - a.complexity)[0]?.path;
  renderTree();
  if (first) show(first);
  else selectView("structure");
}
