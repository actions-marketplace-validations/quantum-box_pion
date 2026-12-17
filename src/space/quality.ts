// The review is built from one JSON payload. No repository, verifier or
// other network access is needed when the saved page is opened.
function pionQuality({
  insights,
  element,
  button,
  link,
  source,
  codeAt,
  detail,
  heading,
  related,
  follow,
  fileLink,
  fileByPath,
  hasApi,
  functionIds,
  symbolLink,
  evidence,
}: QualityUI) {
  const { symbols, functions, quality: q } = insights;
  const metrics = q.functions;
  const { inputs, candidates, rules, timeline, checks, trace } = q;
  const edits = q.mutations?.mutations ?? [];
  const setUp = (flags: string) => "cargo pion space --scip target/pion/index.scip " + flags;
  const warning = "review-warning",
    ok = "review-ok";
  const inputKinds = {
    include: "埋め込み",
    sql: "SQL",
    binary: "実行ファイル",
    file: "ファイル読込",
    file_write: "ファイル書込",
    build: "ビルド入力",
    environment: "環境変数",
  };
  const outcomes = {
    listed: "未実行",
    killed: "テストで検出",
    survived: "変更後も通過",
    build_error: "ビルド失敗",
    timeout: "時間切れ",
    inconclusive: "判定不能",
  };
  const checkKinds = { implementation: "実装", model: "モデル", specification: "仕様", build: "ビルド設定" };
  const results = { passed: "成功", failed: "失敗", skipped: "スキップ", inconclusive: "判定不能" };
  const where = (id: SymbolId) => symbols[id].site?.path ?? "";
  const location = (site: Site | null) => (site ? site.path + ":" + site.line : "定義位置なし");
  const title = (text: string) => detail.append(element("h3", text));
  const line = (text: string, color?: string) => detail.append(element("p", text, color));
  const snippet = (text: string) => detail.append(element("pre", text, "review-code"));
  const file = (path: string) => (fileByPath.has(path) ? fileLink(path) : element("code", path));
  const fnName = (id: SymbolId) => symbols[id].name;
  const isSurvivor = (edit: MutationEdit) => edit.current && edit.outcome === "survived";
  const mapped = (job: CheckJob) => [...new Set(job.inputs.flatMap((input) => input.functions))];
  const testName = (id: SymbolId) => {
    const test = symbols[id];
    const target = q.test_targets[where(id)];
    return (target ? target + " · " : "") + (test.test ?? test.name);
  };
  // One row per test. Preserve the two sets of functions independently:
  // a static reference can be unexecuted and a CLI call can be unindexed.
  const byTest = new Map<SymbolId, SingleTest>();
  for (const [kind, groups] of [
    ["indexed", q.single_tests],
    ["observed", q.observed_single_tests],
  ] as const) {
    for (const { test, functions } of groups) {
      const group = byTest.get(test) ?? { test, indexed: [], observed: [], functions: [] };
      group[kind] = functions;
      byTest.set(test, group);
    }
  }
  const singles = [...byTest.values()];
  for (const item of singles) item.functions = [...new Set([...item.indexed, ...item.observed])];
  singles.sort((a, b) => b.functions.length - a.functions.length);
  const observedTests = (id: SymbolId) => trace?.nodes[id]?.tests ?? [];
  const otherTest = (id: SymbolId, test: SymbolId) =>
    metrics[id].test_witnesses.some((t) => t !== test) || observedTests(id).some((t) => t !== test);
  const noAlternative = (id: SymbolId, test: SymbolId) => !hasApi(id) && !otherTest(id, test);
  const join = (nodes: Node[], separator = " → ") => {
    const body = document.createDocumentFragment();
    nodes.forEach((node, i) => {
      if (i) body.append(separator);
      body.append(node);
    });
    return body;
  };
  function figures(entries: Figure[], container = detail) {
    const block = element("dl", undefined, "review-metrics");
    for (const [label, value, color] of entries) {
      const cell = element("div");
      cell.append(element("dt", label), element("dd", value, color));
      block.append(cell);
    }
    container.append(block);
  }
  function actions(container: HTMLElement, entries: ReviewAction[]) {
    for (const [label, view, item, search] of entries) {
      if (item != null) container.append(button(label, () => follow(view, item, search)));
    }
  }
  function fileActions(path: string, container: HTMLElement) {
    design.actionsFor(path, container);
    const inFile = candidates.filter((c) => where(c.function) === path);
    const refs = inputs.filter((i) => i.site.path === path || i.target === path);
    const changes = edits.filter((e) => e.path === path);
    actions(container, [
      ["改善候補 " + inFile.length, "candidates", inFile[0], path],
      ["外部入力 " + refs.length, "inputs", refs[0], path],
      ["変異テスト " + changes.length, "mutations", changes[0], path],
    ]);
  }
  const signals = {
    branches: ["分岐の複雑さ", "境界条件をテストで固定し、独立した条件判定を別の関数に切り出せるか確認します。"],
    dependents: ["直接の依存元", "依存元の使い方を比較し、一部だけが使う責務を切り離せるか確認します。"],
    file_changes: [
      "ファイルの変更回数",
      "よく一緒に変わるファイルを確認し、変更理由ごとに責務を分けられるか検討します。",
    ],
    cycle_reference: ["循環を作る参照", "循環参照の画面で、この関数からの依存を外した場合を試せます。"],
    no_check: [
      "テスト・API の静的経路なし",
      "公開される振る舞いを確認し、変更前の出力を記録するテストを検討します。",
    ],
    one_test: ["静的経路でテストが1件", "このテストに依存する範囲と、独立して確かめたい条件を見直します。"],
    survived: [
      "変異後も通過",
      "変更した条件を区別できる入力と期待値を検討します。等価な変更の可能性も確認してください。",
    ],
  };
  const describe = (r: Signal) => signals[r.kind][0] + (r.count == null ? "" : " " + r.count);
  function renderCandidate(c: Candidate) {
    const id = c.function,
      site = symbols[id].site;
    if (!site) return;
    title(fnName(id));
    detail.append(source(site));
    codeAt(site);
    figures([
      ["分岐の複雑さ", metrics[id].complexity ?? "—"],
      ["直接の依存元", symbols[id].dependents.length],
      ["ファイル変更", fileByPath.get(site.path)?.changes ?? "—"],
    ]);
    const controls = element("div", undefined, "review-actions");
    actions(controls, [
      ["影響とテスト経路", "functions", id],
      ["変異を確認", "mutations", edits.find((e) => isSurvivor(e) && e.function === id)],
      ["循環を試す", "cycles", insights.cycles.find((g) => g.files.includes(site.path))],
      [
        "同時変更",
        "pairs",
        insights.history?.pairs.find((p) => p.left === site.path || p.right === site.path),
        site.path,
      ],
    ]);
    detail.append(controls);
    for (const reason of c.reasons) {
      heading(describe(reason));
      if (reason.kind === "no_check" && observedTests(id).length) {
        line(
          "今回の実測ではテストから呼ばれています。実行経路をたどり、変更したい条件が検証されているか確認します。"
        );
      } else line(signals[reason.kind][1]);
    }
    runtimePaths(id);
  }

  function renderInput(item: SourceInput) {
    title(item.target ?? item.name);
    line(inputKinds[item.kind] + "  ·  " + item.name);
    detail.append(source(item.site));
    codeAt(item.site);
    if (item.target) {
      const block = element("div");
      block.append(fileLink(item.site.path), " → ", file(item.target));
      detail.append(block);
    } else if (item.kind === "environment") {
      line("変数名だけを記録しました。値は読み取りません。");
    } else {
      line("入力先を一意に解決できませんでした。マクロの展開内容やパスの組み立てを確認してください。", warning);
    }
    const owners = [];
    if (item.owner_line) {
      for (const [id, node] of symbols.entries()) {
        if (
          (functionIds.has(id) || node.test != null) &&
          where(id) === item.site.path &&
          node.site?.line === item.owner_line
        )
          owners.push(id);
      }
    }
    if (owners.length === 1) {
      const [owner] = owners;
      heading(functionIds.has(owner) ? "この入力を使う関数" : "この入力を使うテスト");
      detail.append(symbolLink(owner));
      if (functionIds.has(owner)) {
        const data = impact(owner);
        related("静的経路でつながるテスト", data.tests, (id) => route(data, id, testName(id)));
        runtimePaths(owner);
      }
      if (item.kind === "binary" && item.target) {
        const launches =
          trace?.links.filter((l) => l.via_command && l.caller === owner && where(l.callee) === item.target) ?? [];
        related("実測した CLI 起動", launches, (l) => link(fnName(l.callee), () => follow("trace", l)));
      }
    }
    const refs = inputs.filter(
      (i) =>
        i !== item &&
        (item.target
          ? i.target === item.target
          : item.kind === "environment" && i.kind === item.kind && item.name === i.name)
    );
    related("同じ入力の参照箇所", refs, (i) => link(location(i.site), () => follow("inputs", i)));
  }

  function renderSingle(item: SingleTest) {
    const t = symbols[item.test];
    title(testName(item.test));
    if (t.site) detail.append(source(t.site));
    const withApi = item.functions.filter(hasApi);
    const alternatives = item.functions.filter((id) => otherTest(id, item.test));
    const none = item.functions.filter((id) => noAlternative(id, item.test));
    const trial = element("div", undefined, "review-trial");
    const label = element("label", undefined, "review-label");
    const toggle = element("input");
    toggle.type = "checkbox";
    label.append(toggle, "このテストを実行対象から外してみる");
    const result = element("div");
    result.setAttribute("role", "status");
    function update() {
      result.replaceChildren();
      figures(
        [
          ["静的経路でこの1件", item.indexed.length],
          ...(trace ? [["今回の実測でこの1件", item.observed.length] satisfies Figure] : []),
          ["API 経路あり", withApi.length],
          ["残る経路なし", toggle.checked ? none.length : 0, toggle.checked && none.length ? warning : ""],
        ],
        result
      );
      if (toggle.checked) {
        if (item.indexed.length)
          result.append(element("p", item.indexed.length + " 関数が索引上の唯一の Rust テスト経路を失います。"));
        if (item.observed.length)
          result.append(element("p", item.observed.length + " 関数で今回の実測に対応するテストがなくなります。"));
        result.append(element("p", "ほかのテストや API シナリオを確認できない関数は " + none.length + " 件です。"));
      } else {
        result.append(
          element(
            "p",
            item.functions.length +
              " 関数で、このテストだけが" +
              (trace ? "静的経路または今回の実測" : "静的経路") +
              "で見つかりました。"
          )
        );
      }
    }
    toggle.onchange = update;
    update();
    trial.append(label, result);
    detail.append(trial);
    related("外すとほかのテストや API 経路が見つからない関数", none, symbolLink);
    related("別のテスト経路または実測がある関数", alternatives, symbolLink);
    related("API シナリオへの経路が残る関数", withApi, symbolLink);
    if (trace) {
      related("静的経路がこの1件の関数", item.indexed, symbolLink);
      related("今回の実測でこの1件にだけ対応する関数", item.observed, symbolLink);
    }
  }

  function renderMutation(m: MutationEdit) {
    title(outcomes[m.outcome]);
    if (m.current) {
      detail.append(source(m));
      codeAt(m);
    } else {
      detail.append(element("code", location(m)));
      line("現在のソースと一致しないか、索引外のファイルです。改善候補には含めていません。", warning);
    }
    const block = element("div", undefined, "review-change");
    block.append(
      element("small", "変更前"),
      element("code", m.original),
      element("small", "変更後"),
      element("code", m.replacement, warning)
    );
    detail.append(block);
    figures([
      ["変更前の通過数", q.mutations?.baseline_tests ?? "—"],
      ["変更後の所要時間", m.outcome === "listed" ? "—" : (m.elapsed_ms / 1000).toFixed(2) + " 秒"],
    ]);
    if (m.outcome === "survived") line(signals.survived[1], warning);
    if (m.outcome === "listed")
      line("変更候補の一覧です。信頼できるプロジェクトで --execute を指定するとテストを実行します。");
    if (!["killed", "survived", "listed"].includes(m.outcome))
      line("テストの有効性を判定できませんでした。", warning);
    if (m.function != null) {
      heading("対象関数と影響範囲");
      detail.append(symbolLink(m.function));
    }
    related("変更を検出したテスト", m.failed_tests, (name) => element("code", name));
  }

  function renderRule(rule: RuleFinding) {
    title(rule.id);
    line(rule.indirect ? "間接依存を含めて禁止" : "直接依存を禁止");
    snippet(rule.from + " → " + rule.deny);
    if (rule.except.length) line("端点の例外 · " + rule.except.join(" / "));
    figures([
      ["対象元", rule.sources],
      ["禁止先", rule.targets],
      ["違反", rule.violations, rule.violations ? warning : ""],
    ]);
    if (!rule.sources || !rule.targets)
      line("一致するパスがありません。設定と索引の範囲を確認してください。", warning);
    else if (!rule.violations) line("解析した依存関係の範囲で違反は見つかりませんでした。", ok);
    if (rule.examples.length < rule.violations) line("先頭 " + rule.examples.length + " 件の例を収録しています。");
    related("違反した経路", rule.examples, (route) => {
      const block = element("details", undefined, "review-route");
      const names = [route[0].reference.path, ...route.map((h) => h.target)];
      block.append(element("summary", names.join(" → ")));
      block.addEventListener(
        "toggle",
        () => {
          for (const hop of route)
            block.append(
              evidence({
                reference: hop.reference,
                definition: { path: hop.target, line: hop.line },
                symbol: hop.symbol,
              })
            );
        },
        { once: true }
      );
      block.open = route === rule.examples[0];
      return block;
    });
  }

  // Start from the current graph and undo only later deltas. A report with
  // many snapshots still embeds each unchanged edge just once.
  type MarkedFile = [path: string, mark: string];
  let centerPath = "";
  function periodGraph(step: Period) {
    const index = timeline.indexOf(step);
    const edges = new Map(
      insights.files.map((f) => [f.path, new Set(f.dependencies.map((e) => e.definition.path))])
    );
    for (let i = timeline.length - 1; i > index; i--) {
      const d = timeline[i].delta;
      if (!d) continue;
      for (const path of d.removed_files) edges.set(path, new Set());
      for (const [a, b] of d.added_edges) edges.get(a)?.delete(b);
      for (const [a, b] of d.removed_edges) edges.get(a)?.add(b);
      for (const path of d.added_files) edges.delete(path);
    }
    if (!edges.size) return;
    const before = step.delta;
    const added = before?.added_edges ?? [],
      removed = before?.removed_edges ?? [];
    const touched = new Set([...added.flat(), ...removed.flat()]);
    const paths = [...edges.keys()].sort();
    const degree = new Map(paths.map((p) => [p, edges.get(p)!.size]));
    for (const out of edges.values()) for (const p of out) degree.set(p, (degree.get(p) ?? 0) + 1);
    // Edited files come next, then a file a design change names.
    const edited = new Set([
      ...changed_rust_paths,
      ...(before?.changes ?? []).flatMap((c) => (c.site ? [c.site.path] : [c.subject])),
    ]);
    if (!edges.has(centerPath)) {
      const rank = (p: string) => (touched.has(p) ? 2 : edited.has(p) ? 1 : 0);
      centerPath = [...paths].sort((a, b) => rank(b) - rank(a) || degree.get(b)! - degree.get(a)!)[0];
    }
    const panel = element("div", undefined, "period-graph");
    const label = element("label", "中心ファイル");
    const select = element("select");
    for (const path of paths) select.add(new Option(path, path));
    const graph = element("div", undefined, "period-drawing");
    const caption = element("small");
    const controls = element("div", undefined, "review-actions");
    let limit = 5;
    const more = button("さらに表示", () => {
      limit += 8;
      draw();
    });
    const currentFile = button("現在の参照箇所", () => follow("files", fileByPath.get(centerPath)));
    controls.append(more, currentFile);
    label.append(select);
    panel.append(label, graph, caption, controls);
    detail.append(panel);
    const svg = (tag: keyof SVGElementTagNameMap, attrs: Record<string, string | number>, text?: string) => {
      const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
      for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v));
      if (text != null) node.textContent = text;
      return node;
    };
    function center(path: string, focus: boolean) {
      centerPath = path;
      limit = 5;
      draw();
      if (focus) select.focus({ preventScroll: true });
    }
    select.onchange = () => center(select.value, false);
    function stacked(sides: MarkedFile[][], name: string) {
      const stack = element("div", undefined, "period-stack");
      stack.setAttribute("role", "group");
      stack.setAttribute("aria-label", name);
      function group(items: MarkedFile[], label: string) {
        const targets = element("div");
        for (const [path, mark] of items) {
          const target = edges.has(path)
            ? button(mark + path, () => center(path, true))
            : element("code", mark + path);
          if (mark) target.classList.add(mark === "+ " ? "review-ok" : "review-warning");
          targets.append(target);
        }
        stack.append(element("small", label), targets);
      }
      if (sides[0].length) group(sides[0], "参照元");
      stack.append(
        element("small", sides[0].length ? "↓ 中心" : "中心"),
        element("code", centerPath, "period-center")
      );
      if (sides[1].length) group(sides[1], "↓ 参照先");
      return stack;
    }
    function draw() {
      select.value = centerPath;
      const left = new Map<string, string>(),
        right = new Map<string, string>();
      for (const [from, targets] of edges) if (targets.has(centerPath)) left.set(from, "");
      for (const to of edges.get(centerPath) ?? []) right.set(to, "");
      for (const [mark, changes] of [
        ["+ ", added],
        ["− ", removed],
      ] as const) {
        for (const [from, to] of changes) {
          if (to === centerPath) left.set(from, mark);
          if (from === centerPath) right.set(to, mark);
        }
      }
      const ordered = (group: Map<string, string>) =>
        [...group].sort(([a, x], [b, y]) => y.length - x.length || a.localeCompare(b)).slice(0, limit);
      const sides = [ordered(left), ordered(right)];
      const n = Math.max(1, sides[0].length, sides[1].length);
      const h = n * 43,
        mid = h / 2 + 26;
      const name = step.label + " · " + centerPath + " のファイル参照";
      const canvas = svg("svg", { viewBox: "0 0 600 " + (h + 52), role: "group", "aria-label": name });
      for (const [i, text] of ["参照元", "中心", "参照先"].entries()) {
        canvas.append(
          svg("text", { x: 87 + i * 213, y: 16, fill: "#acbfd6", "text-anchor": "middle", "font-size": 13 }, text)
        );
      }
      function node(path: string, x: number, y: number, mark: string, active = false) {
        const isTarget = !active && edges.has(path);
        const color = active ? "#a9d2ff" : mark === "+ " ? "#80e5c1" : mark ? "#ffc481" : "#c5d7f1";
        const g = svg("g", { "aria-label": mark + path });
        g.append(
          svg("title", {}, path),
          svg("rect", {
            x: x - 84,
            y: y - 16,
            width: 168,
            height: 32,
            rx: 5,
            fill: active ? "#203b58" : "#142438",
            stroke: mark || active ? color : "#3c536e",
          })
        );
        const name = mark + path;
        g.append(
          svg(
            "text",
            { x, y: y + 4, fill: color, "text-anchor": "middle", "font-size": 12, "font-family": "var(--mono)" },
            name.length > 21 ? mark + "…" + path.slice(-18) : name
          )
        );
        if (isTarget) {
          g.setAttribute("tabindex", "0");
          g.setAttribute("role", "button");
          g.onclick = () => center(path, true);
          g.onkeydown = (e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              center(path, true);
            }
          };
        }
        canvas.append(g);
        return color;
      }
      node(centerPath, 300, mid, "", true);
      sides.forEach((side, i) =>
        side.forEach(([path, mark], j) => {
          const y = mid + (j - (side.length - 1) / 2) * 43;
          const color = node(path, i ? 513 : 87, y, mark);
          const x = i ? 384 : 171,
            start = i ? mid : y,
            end = i ? y : mid;
          canvas.append(
            svg("path", {
              d: "M " + x + " " + start + " c 23 0 17 " + (end - start) + " 39 " + (end - start),
              stroke: color,
              fill: "none",
              "stroke-dasharray": mark === "− " ? "4 3" : "none",
            }),
            svg("path", { d: "M " + (x + 38) + " " + (end - 4) + " l 6 4 -6 4 Z", fill: color })
          );
        })
      );
      graph.replaceChildren(canvas, stacked(sides, name));
      caption.textContent =
        left.size || right.size
          ? "ファイルを選ぶと中心が移ります。" + (before ? " ＋ 追加  /  − 削除（破線）" : "")
          : "この時点では他ファイルとの参照はありません。";
      more.hidden = Math.max(left.size, right.size) <= limit;
      currentFile.hidden = !fileByPath.has(centerPath);
    }
    draw();
  }

  function renderStep(step: Period) {
    const d = step.delta;
    title(step.label);
    const totals = () =>
      figures([
        ["索引ファイル", step.files],
        ["参照", step.edges],
        ["循環グループ", step.cycles],
        ["テスト経路あり", step.with_test + " / " + step.functions],
      ]);
    if (!d) {
      totals();
      if (timeline.length > 1) periodGraph(step);
      design.timeline(step);
      line(
        "比較の起点です。" +
          (timeline.length === 1 ? "以前の解析結果を古い順に --snapshot で指定してください。" : "")
      );
      if (timeline.length === 1)
        snippet(
          "cargo pion insights --scip target/pion/index.scip --label before --format json > before.json\n\n" +
            setUp("--snapshot before.json --label after")
        );
      return;
    }
    // The verdict first: what got worse, then what needs a decision.
    line(timeline[timeline.indexOf(step) - 1].label + " からの変化");
    design.timeline(step);
    const change = (a: unknown[], b: unknown[]) => "+" + a.length + " / −" + b.length;
    figures([
      ["参照", change(d.added_edges, d.removed_edges)],
      ["循環グループ", change(d.added_cycles, d.removed_cycles)],
      ["テスト経路", change(d.gained_tests, d.lost_tests)],
    ]);
    totals();
    periodGraph(step);
    if (d.added_files.length || d.removed_files.length) {
      line("索引の対象が変わっています。ファイルの追加・削除や、解析範囲の違いも差分に含まれます。", warning);
    }
    function changedFn(f: HistoricalFunction) {
      if (step === timeline.at(-1)) {
        const id = functions.find((id) => where(id) === f.path && fnName(id) === f.name);
        if (id != null) return symbolLink(id);
      }
      return element("code", f.name + " · " + location(f));
    }
    const edge = (paths: string[]) => join(paths.map(file));
    const group = (paths: string[]) => join(paths.map(file), " · ");
    related("最後のテスト経路を失った関数", d.lost_tests, changedFn);
    related("テスト経路が加わった関数", d.gained_tests, changedFn);
    related("移動・改名の候補", d.moved, (m) =>
      join([element("code", m.from.name + " · " + location(m.from)), changedFn(m.to)])
    );
    related("新しい循環グループ", d.added_cycles, group);
    related("なくなった循環グループ", d.removed_cycles, group);
    related("増えた参照", d.added_edges, edge);
    related("減った参照", d.removed_edges, edge);
    related("索引に追加", d.added_files, file);
    related("索引から除外", d.removed_files, file);
  }
  const traceKind = (l: TraceLink) =>
    l.via_command ? "cli" : !l.static_reference ? "observed" : l.hits ? "both" : "static";
  const traceLabel = {
    cli: "CLI 起動",
    observed: "実測のみ",
    static: "静的参照のみ",
    both: "参照・実測ともにあり",
  };
  const matched = Object.keys(trace?.nodes ?? {}).map(Number);
  const hit = matched.filter((id) => trace!.nodes[id].hits > 0);
  // A caller and callee can each be reached by several different tests.
  // Only combine edges reported under the same test. Build the reverse
  // index once, and walk it only when a reviewer expands a specific route.
  let callers: Map<SymbolId, TraceLink[]> | undefined;
  function runtimeRoute(test: SymbolId, target: SymbolId) {
    if (!trace) return null;
    if (!callers) {
      callers = new Map();
      for (const edge of trace.links) {
        if (!edge.hits || !edge.tests.length) continue;
        if (!callers.has(edge.callee)) callers.set(edge.callee, []);
        callers.get(edge.callee)!.push(edge);
      }
    }
    const next = new Map<SymbolId, TraceLink | null>([[target, null]]),
      queue = [target];
    for (const id of queue) {
      if (id === test) {
        const path = [];
        for (let edge = next.get(test); edge; edge = next.get(edge.callee)) path.push(edge);
        return path;
      }
      for (const edge of callers.get(id) ?? []) {
        if (next.has(edge.caller) || !edge.tests.includes(test)) continue;
        next.set(edge.caller, edge);
        queue.push(edge.caller);
      }
    }
    return null;
  }
  function runtimePaths(target: SymbolId, lastEdge?: TraceLink) {
    const tests = lastEdge ? lastEdge.tests : observedTests(target);
    related("実行時に確認したテスト", tests, (test) => {
      const block = element("details", undefined, "review-route runtime-route");
      const summary = element("summary", testName(test));
      block.append(summary);
      summary.addEventListener(
        "click",
        () => {
          const path = runtimeRoute(test, lastEdge ? lastEdge.caller : target);
          if (!path) {
            block.append(
              symbolLink(test),
              element("p", "テストとの対応はありますが、途中の呼び出しをすべて照合できませんでした。")
            );
            return;
          }
          if (lastEdge) path.push(lastEdge);
          const steps = element("ol", undefined, "review-path");
          const first = element("li");
          first.append(symbolLink(test));
          steps.append(first);
          for (const edge of path) {
            const row = element("li");
            row.append(
              symbolLink(edge.callee),
              "  ",
              link(traceLabel[traceKind(edge)], () => follow("trace", edge))
            );
            steps.append(row);
          }
          block.append(
            steps,
            element(
              "small",
              "同じテストで観測した呼び出しをつないだ経路例です。実行順序や一度の呼び出し履歴は記録していません。"
            )
          );
        },
        { once: true }
      );
      return block;
    });
  }
  function renderTrace(l: TraceLink) {
    if (!trace) return;
    const kind = traceKind(l);
    title(traceLabel[kind]);
    detail.append(join([symbolLink(l.caller), symbolLink(l.callee)]));
    figures([
      ["この経路の観測回数", l.hits],
      ["実行全体のテスト", trace.baseline_tests],
      ["観測した定義", hit.length + " / " + matched.length],
    ]);
    line(
      kind === "cli"
        ? "テスト用の実行ファイルを、左の関数で作ったコマンドから起動しました。"
        : kind === "static"
          ? "今回の実行でこのつながりは観測されませんでした。値の参照や登録、未実行の分岐も含まれます。"
          : kind === "observed"
            ? "同じスレッドで、直接の静的参照が見つからない呼び出しを観測しました。計測対象外の関数が間にある場合があります。"
            : "静的な参照と同じ向きの呼び出しを観測しました。"
    );
    runtimePaths(l.callee, l);
    if (l.hits && !l.tests.length) line("計測したテストとの対応は不明です。");
    for (const [label, id] of [
      ["呼び出し側", l.caller],
      ["呼び出された側", l.callee],
    ] as const) {
      const site = symbols[id].site;
      heading(label);
      detail.append(source(site));
      codeAt(site);
    }
    if (trace.excluded_probes || trace.skipped_routines || trace.skipped_files.length) {
      line(
        "照合できない定義 " +
          trace.excluded_probes +
          " 件  ·  計測対象外の関数 " +
          trace.skipped_routines +
          " 件  ·  構文解析対象外 " +
          trace.skipped_files.length +
          " ファイル"
      );
      related("ソースが変わったため照合できないファイル", trace.stale, file);
      related("索引に対応する定義がないファイル", trace.unmatched, file);
    }
  }
  function renderJob(job: CheckJob) {
    title(job.id);
    if (job.invariant) line(job.invariant);
    if (job.result)
      line(
        "外部結果 · " + results[job.result.outcome] + "  /  " + job.result.revision,
        job.result.outcome === "failed" ? warning : ""
      );
    else line("このジョブの検証結果は取り込まれていません。");
    if (!job.inputs.length) line("入力が未指定のため、検証ジョブは毎回選定されます。", warning);
    for (const input of job.inputs) {
      heading(checkKinds[input.kind]);
      detail.append(element("code", input.path + (input.symbol ? " · " + input.symbol : "")));
      if (!input.available) line("Git で未追跡、または参照できない入力です。", warning);
      if (input.symbol && !input.functions.length) line("指定した関数を一意に照合できませんでした。", warning);
      related("関連する関数", input.functions, symbolLink);
    }
  }

  // Only walk the selected symbol. Save one shortest predecessor for each
  // dependent, so a cycle or a widely used helper does not expand all paths.
  function impact(start: SymbolId) {
    const via = new Map<SymbolId, SymbolId | null>([[start, null]]);
    const queue = [start],
      tests = [],
      affected = [],
      scenarios = new Map<string, SymbolId>();
    for (const id of queue) {
      const node = symbols[id];
      if (id !== start && functionIds.has(id)) affected.push(id);
      if (node.test != null) tests.push(id);
      for (const path of node.scenarios ?? []) {
        if (!scenarios.has(path)) scenarios.set(path, id);
      }
      for (const dependent of node.dependents) {
        if (via.has(dependent)) continue;
        via.set(dependent, id);
        queue.push(dependent);
      }
    }
    return { via, affected, tests, scenarios };
  }
  function route(data: ReturnType<typeof impact>, id: SymbolId, label: string) {
    const block = element("details", undefined, "review-route");
    block.append(element("summary", label));
    block.addEventListener(
      "toggle",
      () => {
        const trail = element("ol", undefined, "review-path");
        const ids = [];
        for (let step: SymbolId | null | undefined = id; step != null; step = data.via.get(step)) ids.push(step);
        for (const step of ids.reverse()) {
          const row = element("li");
          row.append(symbolLink(step));
          trail.append(row);
        }
        block.append(trail);
      },
      { once: true }
    );
    return block;
  }
  // The heading and expanded impact details share a single traversal.
  function functionSummary(id: SymbolId) {
    const latest = impact(id);
    const m = metrics[id],
      observed = trace?.nodes[id];
    figures([
      ["影響先の関数", latest.affected.length],
      ["静的経路のテスト", latest.tests.length],
      ["API シナリオ", latest.scenarios.size],
      ["分岐の複雑さ", m.complexity ?? "—"],
    ]);
    const single = latest.tests.length === 1 ? byTest.get(latest.tests[0]) : null;
    const measured = observed?.tests.length === 1 ? byTest.get(observed.tests[0]) : null;
    const links = element("div", undefined, "review-actions");
    design.actionsFor(where(id), links, id);
    actions(links, [
      ["唯一のテストを外すと？", "singles", single],
      ["実測の1件を外すと？", "singles", measured !== single ? measured : null],
      ["改善の根拠", "candidates", candidates.find((c) => c.function === id)],
      ["変異テスト", "mutations", edits.find((e) => e.function === id)],
      ["仕様を確認", "checks", checks.find((job) => job.inputs.some((i) => i.functions.includes(id)))],
      ["実行トレース", "trace", trace?.links.find((l) => l.caller === id || l.callee === id), fnName(id)],
    ]);
    if (links.childElementCount) detail.append(links);
    if (observed)
      line(
        observed.hits
          ? "今回のテスト実行で " + observed.hits + " 回観測  ·  対応したテスト " + observed.tests.length + " 件"
          : "計測対象ですが、今回のテスト実行では観測されませんでした。",
        observed.hits ? ok : warning
      );
    return latest;
  }
  function functionImpact(id: SymbolId, data: ReturnType<typeof impact>) {
    const block = element("details", undefined, "review-trial");
    block.append(element("summary", "影響を受ける関数・テスト・API をすべて調べる"));
    block.addEventListener(
      "toggle",
      () => {
        if (!data.tests.length && !data.scenarios.size && !data.affected.length)
          block.append(element("p", "現在の索引では他の関数やテストに到達できません。"));
        related("到達できるテスト", data.tests, (test) => route(data, test, testName(test)), block);
        related("API シナリオ", [...data.scenarios], ([path, handler]) => route(data, handler, path), block);
        related("影響を受ける関数", data.affected, (i) => route(data, i, fnName(i)), block);
      },
      { once: true }
    );
    detail.append(block);
    runtimePaths(id);
    related(
      "この関数の外部入力",
      inputs.filter((i) => i.site.path === where(id) && i.owner_line === symbols[id].site?.line),
      (i) => link(i.name, () => follow("inputs", i))
    );
    related(
      "仕様と検証",
      checks.filter((job) => job.inputs.some((i) => i.functions.includes(id))),
      (job) => link(job.id, () => follow("checks", job))
    );
    related(
      "変異テスト",
      edits.filter((e) => e.function === id),
      (e) => link(location(e) + " · " + outcomes[e.outcome], () => follow("mutations", e))
    );
  }

  const totalLinks = trace?.links.length ?? 0;
  const traceRows: TraceRow[] = trace
    ? [...trace.links, ...matched.map((node) => ({ node, ...trace.nodes[node] }))]
    : [];
  const tracePaths = (l: TraceRow) => (l.node != null ? [l.node] : [l.caller, l.callee]);
  const unavailable = trace ? trace.excluded_probes + trace.skipped_routines : 0;
  const design = pionDesign({
    insights,
    element,
    button,
    link,
    source,
    codeAt,
    detail,
    heading,
    related,
    follow,
    file,
    fileByPath,
    symbolLink,
    evidence,
    figures,
    title,
    line,
    where,
    fnName,
    actions,
    warning,
    ok,
    join,
  });
  const views: QualityViews = {
    ...design.views,
    candidates: {
      items: candidates,
      unit: "関数 · テスト通過の変異を優先",
      placeholder: "関数・理由・パスで検索",
      options: [
        ["all", "全候補"],
        ["survived", "変異後も通過"],
        ["cycle_reference", "循環内の参照"],
        ["branches", "複雑さ 10 以上"],
        ["dependents", "依存元 5 件以上"],
      ],
      accept: (c, mode) => mode === "all" || c.reasons.some((r) => r.kind === mode),
      paths: (c) => [where(c.function)],
      search: (c) => [fnName(c.function), ...c.reasons.map(describe)].join(" "),
      row: (c) => [
        fnName(c.function),
        location(symbols[c.function].site),
        c.reasons.map(describe).join("  ·  "),
        warning,
      ],
      detail: renderCandidate,
      empty: "複数の根拠が重なる関数は見つかりませんでした。",
      note: "複雑さ10以上、直接の依存元5件以上、循環内への参照のいずれかに、別の根拠が重なる関数を表示。変異後もテストが通った関数は単独でも表示します。",
    },
    inputs: {
      items: inputs,
      unit: "参照箇所",
      placeholder: "ファイル・バイナリ名・環境変数で検索",
      options: [["all", "すべての入力"], ...Object.entries(inputKinds), ["unknown", "未解決"]],
      accept: (i, mode) =>
        mode === "all" || mode === i.kind || (mode === "unknown" && !i.target && i.kind !== "environment"),
      paths: (i) => (i.target ? [i.site.path, i.target] : [i.site.path]),
      search: (i) => i.name,
      row: (i) => [i.target ?? i.name, location(i.site), inputKinds[i.kind]],
      detail: renderInput,
      empty: "対応するマクロやビルド入力は見つかりませんでした。",
      note: "Rust のソースに書かれた入力を解析します。パスの文字列を解決できても、実行やファイルの存在までは確認できません。",
    },
    singles: {
      items: singles,
      unit: "テスト · 影響する関数が多い順",
      placeholder: "テスト名・関数・パスで検索",
      options: [
        ["all", "すべてのテスト"],
        ["lost", "ほかに経路がない関数あり"],
        ...(trace
          ? ([
              ["indexed", "静的経路で1件"],
              ["observed", "今回の実測で1件"],
            ] as const)
          : []),
      ],
      accept: (s, mode) =>
        mode === "all" ||
        (mode === "lost"
          ? s.functions.some((i) => noAlternative(i, s.test))
          : (mode === "observed" || mode === "indexed") && s[mode].length > 0),
      paths: (s) => [where(s.test), ...s.functions.map(where)].filter(Boolean),
      search: (s) => [testName(s.test), ...s.functions.map(fnName)].join(" "),
      row: (s) => [
        testName(s.test),
        symbols[s.test].site ? location(symbols[s.test].site) : "定義位置なし",
        "静的経路 " + s.indexed.length + " 関数" + (trace ? "  ·  実測 " + s.observed.length + " 関数" : ""),
        warning,
      ],
      detail: renderSingle,
      empty: "Rust テストが1件だけの関数は見つかりませんでした。",
      note: "同じテストに至る複数の経路は1件です。静的経路と実測は別々に集計し、重複する関数もあります。ソースや実際のテスト計画は変更されません。",
    },
    mutations: {
      items: edits,
      unit: "変異",
      placeholder: "ファイル・関数・失敗したテストで検索",
      options: [
        ["all", "すべての変異"],
        ["survived", "変更後も通過"],
        ["killed", "テストで検出"],
        ["other", "未実行・判定外"],
        ["stale", "ソース不一致・索引外"],
      ],
      accept: (m, mode) =>
        mode === "all" ||
        (mode === "stale" && !m.current) ||
        (m.current && (m.outcome === mode || (mode === "other" && !["killed", "survived"].includes(m.outcome)))),
      paths: (m) => [m.path],
      search: (m) =>
        [m.original, m.replacement, ...m.failed_tests, m.function != null && fnName(m.function)].join(" "),
      row: (m) => [
        m.original + " → " + m.replacement,
        location(m) + ":" + m.column,
        m.current ? outcomes[m.outcome] : "ソース不一致・索引外",
        m.current && m.outcome === "killed" ? ok : warning,
      ],
      detail: renderMutation,
      setup: !q.mutations && [
        "変異テストを取り込む",
        "信頼できるワークスペースでテストを実行し、小さな変更を検出できるか調べます。--execute を外すと候補だけを表示します。",
        "cargo pion mutate --execute --format json src > mutations.json\n" + setUp("--mutations mutations.json"),
      ],
      note: "1回につき1か所だけを変更します。元のテストも実行し、ビルド失敗や時間切れはテストによる検出から除外します。",
    },
    rules: {
      items: rules,
      unit: "ルール",
      placeholder: "ルール名・パスで検索",
      options: [
        ["all", "全ルール"],
        ["issues", "違反あり"],
        ["unmatched", "対象なし"],
      ],
      accept: (r, mode) => mode === "all" || (mode === "issues" ? r.violations > 0 : !r.sources || !r.targets),
      paths: (r) => [r.from, r.deny, ...r.examples.flatMap((p) => p.flatMap((h) => [h.reference.path, h.target]))],
      search: (r) => r.id,
      row: (r) => [
        r.id,
        r.from + " → " + r.deny,
        !r.sources || !r.targets ? "対象なし" : "違反 " + r.violations + " 件",
        !r.sources || !r.targets || r.violations ? warning : ok,
      ],
      detail: renderRule,
      setup: !rules.length && [
        "禁止する依存関係を定義する",
        "ファイルやディレクトリを指定します。間接参照も調べる場合は indirect を有効にしてください。",
        '# policy.toml\n[[rules]]\nid = "domain-to-infra"\nfrom = "src/domain"\ndeny = "src/infra"\nindirect = true\n\n' +
          setUp("--policy policy.toml"),
      ],
      note: "禁止されたファイルの組ごとに最短経路を表示。ファイル参照と解決できた外部入力が対象です。CI では insights --policy <ファイル> --deny-violations を使えます。",
    },
    timeline: {
      items: [...timeline].reverse(),
      unit: "時点 · 新しい順",
      placeholder: "時点名・変更ファイルで検索",
      options: [],
      ignoreChanges: true,
      search: (s) => s.label,
      paths: (s) =>
        s.delta
          ? [
              ...s.delta.added_files,
              ...s.delta.removed_files,
              ...s.delta.added_edges.flat(),
              ...s.delta.removed_edges.flat(),
            ]
          : [],
      row: (s) => [
        s.label,
        s.files + " ファイル · " + s.edges + " 参照 · " + s.cycles + " 循環グループ",
        s.delta
          ? "参照 +" +
            s.delta.added_edges.length +
            " / −" +
            s.delta.removed_edges.length +
            "  ·  経路消失 " +
            s.delta.lost_tests.length
          : "比較の起点",
      ],
      detail: renderStep,
      note: "直前の時点と比較します。ファイルと関数名が一致しない場合は、名前を除くシグネチャと本体が前後で一意に一致した候補を照合します。リンク先は現在のワークスペースです。",
    },
    trace: {
      items: traceRows,
      count: totalLinks || matched.length,
      unit: "件",
      placeholder: "関数・テスト・パスで検索",
      options: [
        ...(totalLinks
          ? ([["links", "全経路"], ["diff", "差異あり"], ...Object.entries(traceLabel)] as const)
          : []),
        ["probes", "計測対象の定義"],
        ["silent", "未観測の定義"],
      ],
      accept: (l, mode) =>
        l.node != null
          ? mode === "probes" || (mode === "silent" && !l.hits)
          : mode === "links" || mode === traceKind(l) || (mode === "diff" && traceKind(l) !== "both"),
      paths: (l) => tracePaths(l).map(where),
      search: (l) => [...tracePaths(l).map(fnName), ...l.tests.map(testName)].join(" "),
      row: (l) => [
        tracePaths(l).map(fnName).join(" → "),
        l.hits + " 回観測  ·  " + l.tests.length + " テスト",
        l.node != null ? location(symbols[l.node].site) : traceLabel[traceKind(l)],
        l.node == null && traceKind(l) !== "both" ? warning : "",
      ],
      detail: (l) => {
        if (!trace) return;
        if (l.node == null) return renderTrace(l);
        title(fnName(l.node));
        detail.append(source(symbols[l.node].site));
        figures([
          ["観測回数", l.hits],
          ["実行全体のテスト", trace.baseline_tests],
        ]);
        runtimePaths(l.node);
        if (functionIds.has(l.node))
          detail.append(link("静的なテスト経路を見る", () => follow("functions", l.node)));
      },
      setup: !trace && [
        "実行中の呼び出しを調べる",
        "信頼できるワークスペースで、計測用の一時コピーを使ったテストを実行してください。",
        "cargo pion trace --format json > trace.json\n" + setUp("--trace trace.json"),
      ],
      empty: "照合できる計測結果がありません。ソースと索引を揃えて再計測してください。",
      note:
        "同一スレッドの呼び出しと静的参照を比較します。別プロセスへの起動は「CLI 起動」と表示します。未観測の経路も別の条件で実行される可能性があります。" +
        (unavailable ? " 計測対象外・照合不可 " + unavailable + " 件。" : ""),
    },
    checks: {
      items: checks,
      unit: "検証ジョブ",
      placeholder: "ジョブ・不変条件・関数で検索",
      options: [],
      paths: (j) => [...j.inputs.map((i) => i.path), ...mapped(j).map(where)],
      search: (j) => [j.id, j.invariant, ...mapped(j).map(fnName)].join(" "),
      row: (j) => [
        j.id,
        j.invariant ?? j.inputs.map((i) => i.path).join(" · "),
        mapped(j).length +
          " 関数  ·  " +
          (j.result ? results[j.result.outcome] + " / " + j.result.revision : "結果未取込"),
      ],
      detail: renderJob,
      setup: !checks.length && [
        "仕様と実装を関連付ける",
        "検証ジョブごとに、不変条件と実装・仕様・モデルの入力を定義できます。",
        '# checks.toml\n[[checks]]\nid = "order-state"\ninvariant = "確定済みの注文は再確定できない"\ninputs = [\n  { kind = "implementation", path = "src/orders.rs" },\n  { kind = "model", path = "spec/orders.tla" },\n]\n\n' +
          setUp("--checks checks.toml"),
      ],
      note: "宣言された実装と仕様の対応を表示します。外部検証結果は記録されたリビジョンの情報です。現在のコードの正しさを保証するものではありません。",
    },
  };
  return { views, fileActions, functionSummary, functionImpact };
}
