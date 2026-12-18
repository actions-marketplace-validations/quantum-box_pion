function pionInsights() {
  const dialog = byId("insights", "dialog");
  const query = byId("insights-query", "input");
  const filter = byId("insights-filter", "select");
  const changed = byId("insights-changed", "input");
  const list = byId("insights-list", "div");
  const detail: HTMLElement = byId("insights-detail", "section");
  const back = byId("back-to-insights", "button");
  const tabs = [...dialog.querySelectorAll<HTMLButtonElement>("button[data-view]")];
  const scroller = required(list.parentElement, "review list container");
  const changedPaths = new Set(changed_rust_paths);
  const fileIds = new Map(
    semanticFiles.map(([crate, path], id) => [nodes[crate].path.replace(/Cargo[.]toml$/, "") + path, id])
  );
  interface BackState {
    view: ViewName;
    current?: ReviewItems[ViewName];
    search: string;
    option: string;
    changed: boolean;
    scroll: number;
    previous: BackState | null;
  }
  let view: ViewName | undefined;
  let current: ReviewItems[ViewName] | undefined;
  let previous: BackState | null = null;

  function element<T extends keyof HTMLElementTagNameMap>(tag: T, text?: string | number, className?: string) {
    const value = document.createElement(tag);
    if (className) value.className = className;
    if (text !== undefined) value.textContent = String(text);
    return value;
  }
  function button(text: string, action: () => void, className?: string) {
    const value = element("button", text, className);
    value.type = "button";
    value.onclick = action;
    return value;
  }
  function open() {
    const compared = insights?.quality.timeline.at(-1)?.delta;
    if (!view && insights?.files.length) activate(compared ? "timeline" : "files");
    selectView("review");
    if (view && !matchMedia("(max-width: 700px)").matches) query.focus();
  }
  byId("browse-insights", "button").onclick = back.onclick = open;
  required(document.querySelector<HTMLButtonElement>("#tabs [data-mode=review]"), "review tab").onclick = open;
  if (!insights?.files.length) {
    byId("insights-scope", "p").textContent = insights
      ? "索引と一致する Rust ファイルがありません。対象のワークスペースを確認してください。"
      : "同じ作業ツリーの SCIP 索引が必要です。";
    byId("insights-start", "div").hidden = false;
    return;
  }
  const {
    files,
    cycles,
    functions,
    symbols,
    tests,
    scenarios,
    untraced_scenarios,
    ambiguous_symbols,
    scenario_diagnostics,
    history,
  } = insights;
  const fileByPath = new Map(files.map((file) => [file.path, file]));
  const incoming = new Map<string, ReferenceEdge[]>(files.map((file) => [file.path, []]));
  for (const file of files) {
    for (const edge of file.dependencies) incoming.get(edge.definition.path)!.push(edge);
  }
  const functionIds = new Set(functions);
  let dependencies: Map<SymbolId, SymbolId[]> | undefined;
  const missing = [...fileIds.keys()]
    .filter((path) => !fileByPath.has(path))
    .map((path) => ({ path, missing: true as const }));
  const pairs = history?.pairs ?? [];
  const hasTest = (id: SymbolId) => symbols[id].next_test != null;
  const hasApi = (id: SymbolId) => symbols[id].next_scenario != null || symbols[id].scenario != null;
  const gap = (id: SymbolId) => !hasTest(id) && !hasApi(id);
  const measured = (id: SymbolId) => insights.quality.trace?.nodes[id]?.tests.length ?? 0;
  const quality = pionQuality({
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
  });
  function fileMetric(file: FileRow, mode: string) {
    if ("missing" in file) return 0;
    if (mode === "changes") return file.changes ?? 0;
    return mode === "out" ? file.dependencies.length : file.incoming;
  }
  const views: ReviewViews = {
    ...quality.views,
    files: {
      items: [...files, ...missing],
      count: files.length,
      options: [
        ["in", "参照元が多い順"],
        ["out", "参照先が多い順"],
        ...(history ? ([["changes", "変更回数が多い順"]] as const) : []),
        ...(missing.length ? ([["missing", "索引なし · " + missing.length]] as const) : []),
      ],
      paths: (file) => [file.path],
      accept: (file, mode) => (mode === "missing") === "missing" in file,
      metric: fileMetric,
      order: (items, mode) =>
        mode === "out" || mode === "changes"
          ? items.sort((a, b) => fileMetric(b, mode) - fileMetric(a, mode))
          : items,
      row: (file) => [
        file.path,
        "missing" in file
          ? "索引なし"
          : "参照元 " +
            file.incoming +
            "  ·  参照先 " +
            file.dependencies.length +
            (history ? "  ·  変更 " + file.changes + " 回" : ""),
      ],
      detail: renderFile,
      note: "定義の中から別のファイルを参照している関係を集計。参照元と参照先はファイル単位で数えます。",
    },
    cycles: {
      items: cycles,
      options: [],
      paths: (group) => group.files,
      row: (group) => [
        group.files.length + " ファイル  ·  " + group.example.length + " ステップで一周",
        group.files.join("  ·  "),
      ],
      detail: renderCycle,
      note: "互いに辿れるファイルを1組にまとめ、グループ内で一周する参照経路を1つ表示します。",
    },
    functions: {
      items: functions,
      options: [
        ["all", "全関数"],
        ["gaps", "静的経路なし · " + functions.filter(gap).length],
        ["test", "静的なテスト経路あり"],
        ...(scenarios ? ([["api", "API あり"]] as const) : []),
        ...(insights.quality.trace
          ? ([
              ["runtime", "実測のみ"],
              ["unknown", "静的経路・実測テストともになし"],
            ] as const)
          : []),
      ],
      paths: (id) => [symbols[id].site?.path ?? ""],
      search: (id) => symbols[id].name,
      accept: (id, mode) => {
        if (mode === "gaps") return gap(id);
        if (mode === "test") return hasTest(id);
        if (mode === "api") return hasApi(id);
        if (mode === "runtime") return !hasTest(id) && measured(id) > 0;
        if (mode === "unknown") return gap(id) && !measured(id);
        return true;
      },
      row: (id) => {
        const { name, site, dependents } = symbols[id];
        const paths = gap(id)
          ? "静的経路なし"
          : [hasTest(id) && "テスト", hasApi(id) && "API"].filter(Boolean).join(" ＋ ");
        return [
          name,
          (site ? site.path + ":" + site.line : "定義位置なし") + "  ·  依存元 " + dependents.length,
          paths + (measured(id) ? "  ·  実測 " + measured(id) + " テスト" : ""),
          gap(id) && !measured(id) ? "review-warning" : "review-ok",
        ];
      },
      detail: renderFunction,
      note: "定義からテストと API シナリオまでの最短経路を各1件表示。経路や実行の記録だけでは、どの条件をテストで検証したかは分かりません。",
    },
    pairs: {
      items: pairs,
      options: history
        ? [
            ["all", "すべての組"],
            ["hidden", "直接参照なし"],
            ["count", "同時変更が多い順"],
          ]
        : [],
      paths: (pair) => [pair.left, pair.right],
      accept: (pair, mode) => mode !== "hidden" || !pair.direct_reference,
      order: (items, mode) => (mode === "count" ? items.sort((a, b) => b.shared - a.shared) : items),
      row: (pair) => [
        pair.left + "  +  " + pair.right,
        pair.shared +
          " 回  ·  " +
          pair.percent +
          "%  ·  " +
          (pair.direct_reference ? "直接参照あり" : "直接参照なし"),
      ],
      detail: renderPair,
      note: history
        ? "Rust の変更を含む " +
          history.inspected +
          " コミットを調査。" +
          history.min_shared +
          " 回以上一緒に変わった組を表示。" +
          "マージと " +
          history.max_files +
          " ファイルを超える変更" +
          (history.excluded ? "（" + history.excluded + " 件）" : "") +
          "は対象外です。"
        : "履歴の分析は --history を指定した場合だけ実行します。",
    },
  };
  sourceUI["source-lines"].addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) return;
    const target = event.target.closest<HTMLButtonElement>("button[data-review-function]");
    if (!target) return;
    changed.checked = false;
    activate("functions", Number(target.dataset.reviewFunction));
    open();
  });
  byId("insights-body", "div").hidden = false;
  byId("insights-scope", "p").textContent =
    "SCIP  " +
    files.length +
    " / " +
    semanticFiles.length +
    " ファイル  ·  " +
    tests +
    " テスト  ·  API シナリオ " +
    scenarios +
    " 件";
  const skipped = insights.quality.missing_sources;
  if (ambiguous_symbols.length || scenario_diagnostics.length || skipped.length) {
    const issues = byId("insights-issues", "details");
    issues.hidden = false;
    required(issues.querySelector("summary"), "issue summary").textContent = [
      skipped.length && "構文解析できなかったファイル " + skipped.length + " 件",
      ambiguous_symbols.length && "定義位置が複数あるシンボル " + ambiguous_symbols.length + " 件",
      untraced_scenarios && "未解決のリクエストを含むシナリオ " + untraced_scenarios + " 件",
    ]
      .filter(Boolean)
      .join("  ·  ");
    issues.addEventListener(
      "toggle",
      () => {
        const body = required(issues.querySelector("div"), "issue details");
        if (skipped.length) body.append(element("p", "複雑さと外部入力の解析から除外 · " + skipped.join(" · ")));
        for (const issue of scenario_diagnostics) {
          const reason = {
            no_handler: "ハンドラが見つかりません",
            graphql_field_not_found: "GraphQL のリゾルバが見つかりません",
            unreadable_request: "リクエストを読み取れません",
            unreadable_file: "ファイルを読み取れません",
            no_requests: "リクエストがありません",
            no_reference_graph: "参照グラフがありません",
          }[issue.reason];
          body.append(
            element("p", [reason, issue.method, issue.path, issue.field].filter(Boolean).join(" ")),
            element("code", issue.scenarios.join(" · "))
          );
        }
        if (ambiguous_symbols.length) {
          body.append(
            element("p", "定義を一つに特定できないため、次のシンボルを参照先とテスト経路から除きました。")
          );
          for (const symbol of ambiguous_symbols) {
            const row = element("p", symbol.name);
            for (const site of symbol.sites) row.append("  ", source(site));
            body.append(row);
          }
        }
      },
      { once: true }
    );
  }
  changed.disabled = !changedPaths.size;
  for (const tab of tabs) {
    const key = tab.dataset.view;
    if (!key || !Object.hasOwn(views, key)) throw new Error("Unknown review tab " + key);
    const name = key as ViewName;
    const spec = views[name];
    tab.append(
      element("span", (name === "pairs" && !history) || spec.setup ? "—" : (spec.count ?? spec.items.length))
    );
    tab.onclick = () => activate(name);
  }
  query.oninput =
    filter.onchange =
    changed.onchange =
      () => {
        previous = null;
        if (view) refresh(view);
      };

  function activate<K extends ViewName>(
    name: K,
    target?: ReviewItems[K],
    search = "",
    option = "",
    parent: BackState | null = null
  ) {
    view = name;
    const spec = views[name];
    previous = parent;
    for (const tab of tabs) tab.setAttribute("aria-pressed", String(tab.dataset.view === view));
    query.value = search;
    query.placeholder =
      spec.placeholder || (view === "functions" ? "関数名・パスで検索" : "ファイル名・パスで検索");
    filter.replaceChildren(...spec.options.map(([value, label]) => new Option(label, value)));
    if (option) filter.value = option;
    filter.hidden = !spec.options.length;
    required(dialog.querySelector<HTMLElement>(".review-tools"), "review tools").hidden =
      (view === "pairs" && !history) || !!spec.setup;
    required(changed.parentElement, "change filter").hidden = !!spec.ignoreChanges;
    byId("insights-note", "p").textContent = spec.note;
    refresh(name, target);
  }
  function follow<K extends ViewName>(name: K, target?: ReviewItems[K], search = "") {
    if (!view) return;
    const state: BackState = {
      view,
      current,
      search: query.value,
      option: filter.value,
      changed: changed.checked,
      scroll: scroller.scrollTop,
      previous,
    };
    changed.checked = false;
    activate(name, target, search, "", state);
    detail.focus({ preventScroll: true });
  }
  function goBack() {
    const state = previous;
    if (!state) return;
    changed.checked = state.changed;
    activate(state.view, state.current, state.search, state.option, state.previous);
    scroller.scrollTop = state.scroll;
    detail.focus({ preventScroll: true });
  }
  function refresh<K extends ViewName>(name: K, target?: ReviewItems[K]) {
    const search = query.value.toLowerCase().trim();
    const spec: ReviewView<ReviewItems[K]> = views[name];
    const mode = filter.value;
    const exactFile = name === "functions" && fileByPath.has(query.value.trim());
    const filtered = spec.items.filter((item) => {
      const paths = spec.paths(item);
      if (changed.checked && !spec.ignoreChanges && !paths.some((path) => changedPaths.has(path))) return false;
      if (exactFile && !paths.includes(query.value.trim())) return false;
      if (
        search &&
        !paths.some((path) => path.toLowerCase().includes(search)) &&
        !spec.search?.(item).toLowerCase().includes(search)
      )
        return false;
      return spec.accept?.(item, mode) ?? true;
    });
    const items = spec.order?.(filtered, mode) ?? filtered;
    const activeIndex = target == null ? -1 : items.indexOf(target);
    const selection = items[activeIndex < 0 ? 0 : activeIndex];
    current = selection;
    const maximum = items.length && spec.metric ? spec.metric(items[0], mode) : 0;
    byId("insights-count", "div").textContent = spec.setup
      ? "データ未取得"
      : spec.unit
        ? items.length + " " + spec.unit
        : view === "cycles"
          ? items.length + " 組の循環参照"
          : view === "functions"
            ? items.length + " 関数 · 直接の依存元が多い順"
            : view === "pairs"
              ? history
                ? items.length + " 組のファイル"
                : "履歴未取得"
              : items.length + " ファイル";
    list.replaceChildren();
    if (!items.length)
      list.append(
        element(
          "p",
          spec.setup
            ? "手順に沿ってデータを追加できます。"
            : spec.items.length
              ? "絞り込み条件を変更してください。"
              : "表示する項目がありません。",
          "review-empty"
        )
      );
    scroller.scrollTop = 0;
    let selectedRow: HTMLButtonElement | undefined;
    let count = 0;
    function more() {
      const batch = document.createDocumentFragment();
      for (const item of items.slice(count, count + 60)) {
        const row = button(
          "",
          () => {
            previous = null;
            selectedRow?.removeAttribute("aria-current");
            selectedRow = row;
            row.setAttribute("aria-current", "true");
            current = item;
            renderDetail(spec, item);
          },
          "review-row"
        );
        if (selection === item) {
          row.setAttribute("aria-current", "true");
          selectedRow = row;
        }
        renderRow(row, spec.row(item));
        if (maximum && spec.metric) {
          const bar = element("meter");
          bar.setAttribute("aria-hidden", "true");
          bar.max = maximum;
          bar.value = spec.metric(item, mode);
          row.append(bar);
        }
        batch.append(row);
        count++;
      }
      if (count < items.length) {
        const expand = button(
          "さらに表示（残り " + (items.length - count) + " 件）",
          () => {
            expand.remove();
            more();
          },
          "review-more"
        );
        batch.append(expand);
      }
      list.append(batch);
    }
    // A link from another view can refer to an item beyond the first page.
    if (activeIndex >= 60) items.unshift(...items.splice(activeIndex, 1));
    more();
    selectedRow?.scrollIntoView({ block: "nearest" });
    renderDetail(spec, selection);
  }
  function renderRow(row: HTMLButtonElement, [name, meta, status, color]: ReturnType<ReviewView<unknown>["row"]>) {
    row.title = name + "\n" + meta;
    row.append(element("strong", name), element("small", meta));
    if (status) row.append(element("small", status, color));
  }
  function link(label: string, action: () => void) {
    return button(label, action, "review-link");
  }
  function showSource(site: SourceLocation) {
    const file = fileIds.get(site.path);
    if (file == null) return;
    dialog.close();
    back.hidden = false;
    jumpToReference({ ...fileLocation(file), line: site.line ?? 1 });
    sourceUI["source-lines"].focus({ preventScroll: true });
  }
  function source(site: SourceLocation | null) {
    if (!site) return element("code", "定義位置なし");
    const label = site.path + (site.line ? ":" + site.line : "");
    return fileIds.has(site.path) ? link(label, () => showSource(site)) : element("code", label);
  }
  function fileLink(path: string) {
    return link(path, () => follow("files", fileByPath.get(path)));
  }
  function codeAt(site: Site | null, container: HTMLElement = detail) {
    if (!site) return;
    const id = fileIds.get(site.path);
    if (id == null) return;
    const location = semanticFiles[id];
    if (!location) return;
    const [crate, path] = location;
    const line = sourcePayload[crate]?.[path]?.split("\n")[site.line - 1]?.trim();
    if (line) container.append(element("pre", line, "review-code"));
  }
  function evidence(edge: EvidenceEdge, prefix = "") {
    const block = element("div", undefined, "review-edge");
    block.append(element("code", prefix + edge.symbol), source(edge.reference), " → ", source(edge.definition));
    codeAt(edge.reference, block);
    return block;
  }
  function relation(edge: ReferenceEdge, path: string) {
    const row = element("div", undefined, "review-relation");
    const toggle = button("参照例", () => {
      if (!proof) {
        proof = evidence(edge);
        row.append(proof);
      } else proof.hidden = !proof.hidden;
      toggle.setAttribute("aria-expanded", String(!proof.hidden));
    });
    let proof: HTMLElement | undefined;
    toggle.setAttribute("aria-expanded", "false");
    toggle.setAttribute("aria-label", edge.reference.path + " → " + edge.definition.path + " の参照例");
    row.append(fileLink(path), toggle);
    return row;
  }
  function heading(text: string) {
    detail.append(element("h4", text));
  }
  function related<T>(title: string, items: T[], render: (item: T) => Node, container: HTMLElement = detail) {
    if (!items.length) return;
    container.append(element("h4", title + "  ·  " + items.length));
    const rows = element("div");
    let start = 0;
    const more = button("さらに表示", expand);
    function expand() {
      for (const item of items.slice(start, start + 15)) {
        const row = element("div");
        row.append(render(item));
        rows.append(row);
      }
      start += 15;
      more.hidden = start >= items.length;
    }
    expand();
    container.append(rows, more);
  }
  // Keep the actual reference for each step. Search only the portion
  // needed for the selected pair, without precomputing all pairs.
  function fileRoute(index: Map<string, ReviewFile>, from: string, to: string) {
    const via = new Map<string, ReferenceEdge | null>([[from, null]]);
    const queue = [from];
    for (const path of queue) {
      for (const edge of index.get(path)?.dependencies ?? []) {
        const next = edge.definition.path;
        if (via.has(next)) continue;
        via.set(next, edge);
        if (next === to) {
          const route = [];
          for (let step: ReferenceEdge | null | undefined = edge; step; step = via.get(step.reference.path))
            route.push(step);
          return route.reverse();
        }
        queue.push(next);
      }
    }
    return [];
  }
  function compareFiles(left: string, right: string, container: HTMLElement) {
    const routes = [fileRoute(fileByPath, left, right), fileRoute(fileByPath, right, left)];
    if (routes.every((route) => !route.length)) {
      container.append(element("p", "索引の範囲では、どちらの向きにも参照経路が見つかりません。"));
    }
    for (const route of routes) {
      if (!route.length) continue;
      if (route.length === 1) {
        container.append(evidence(route[0]));
        continue;
      }
      const block = element("details", undefined, "review-route");
      const summary = element("summary", "間接参照の最短経路（" + route.length + " 段） ");
      const files = [route[0].reference.path, ...route.map((edge) => edge.definition.path)];
      summary.append(element("code", files.join(" → ")));
      block.append(summary);
      block.addEventListener(
        "toggle",
        () => {
          block.append(element("p", "ファイル単位で参照をつないでいます。関数の呼び出し順は示しません。"));
          related("参照例", route, evidence, block);
        },
        { once: true }
      );
      container.append(block);
    }
    const targets = (path: string) => fileByPath.get(path)?.dependencies.map((edge) => edge.definition.path) ?? [];
    const fromRight = new Set(targets(right));
    related(
      "共通の参照先",
      targets(left).filter((path) => fromRight.has(path)),
      fileLink,
      container
    );
  }
  function routePicker(from: string) {
    const block = element("details", undefined, "review-trial");
    block.append(element("summary", "2ファイル間の経路を調べる"));
    block.addEventListener(
      "toggle",
      () => {
        const label = element("label", "比較するファイル");
        const select = element("select");
        const results = element("div");
        results.setAttribute("aria-live", "polite");
        const paths = [...fileByPath.keys()].filter((path) => path !== from).sort();
        select.add(new Option("ファイルを選択", ""));
        for (const path of paths) select.add(new Option(path, path));
        select.onchange = () => {
          results.replaceChildren();
          if (select.value) compareFiles(from, select.value, results);
        };
        label.append(select);
        block.append(label, results);
      },
      { once: true }
    );
    return block;
  }
  function renderFile(file: FileRow) {
    detail.append(element("h3", file.path));
    if ("missing" in file) {
      detail.append(
        element("p", "このファイルは SCIP 索引に含まれていないため、参照関係とテスト経路は不明です。"),
        button("ソースを読む", () => showSource(file))
      );
      return;
    }
    detail.append(
      element(
        "p",
        "参照元 " +
          file.incoming +
          " ファイル  ·  参照先 " +
          file.dependencies.length +
          " ファイル" +
          (history ? "  ·  変更 " + file.changes + " 回" : ""),
        "review-stat"
      )
    );
    const actions = element("div", undefined, "review-actions");
    const id = fileIds.get(file.path);
    if (id != null) {
      actions.append(
        button("ソースを読む", () => showSource(file)),
        button("周辺の依存を3Dで見る", () => {
          dialog.close();
          openFileDependencies(id);
        })
      );
    }
    const ids = functions.filter((id) => symbols[id].site?.path === file.path);
    if (ids.length) actions.append(button("テスト経路を調べる", () => follow("functions", ids[0], file.path)));
    detail.append(actions);
    if (ids.length) {
      const missing = ids.filter(gap).length;
      const checks = scenarios ? "テストまたは API シナリオ" : "テスト";
      detail.append(
        element("p", ids.length + " 関数のうち " + (ids.length - missing) + " 件から" + checks + "へ辿れます。")
      );
    }
    quality.fileActions(file.path, actions);
    const cycle = cycles.find((group) => group.files.includes(file.path));
    if (cycle)
      detail.append(link("循環参照を見る（" + cycle.files.length + " ファイル）", () => follow("cycles", cycle)));
    if (files.length > 1) detail.append(routePicker(file.path));
    related("このファイルを参照", incoming.get(file.path) ?? [], (edge) => relation(edge, edge.reference.path));
    related("このファイルから参照", file.dependencies, (edge) => relation(edge, edge.definition.path));
    related(
      "よく一緒に変わるファイル",
      pairs.filter((pair) => [pair.left, pair.right].includes(file.path)),
      (pair) =>
        link((pair.left === file.path ? pair.right : pair.left) + " · " + pair.shared + " 回", () =>
          follow("pairs", pair)
        )
    );
  }
  function renderCycle(group: Cycle) {
    detail.append(
      element("h3", group.files.length + " ファイル間の循環参照"),
      element("p", "参照元のコードと参照先の定義を順に辿ると、最初のファイルに戻ります。")
    );
    cycleTrial(group);
    for (const [index, edge] of group.example.entries()) {
      detail.append(evidence(edge, index + 1 + "  "));
    }
    related("このグループの全ファイル", group.files, fileLink);
  }
  // Iterative DFS on the selected component. An edge to an ancestor
  // witnesses a remaining cycle, even if the original loop has gone.
  function remainingLoop(graph: Map<string, Set<string>>) {
    const seen = new Set<string>();
    const active = new Map<string, number>();
    const stack: { path: string; targets: SetIterator<string> }[] = [];
    function visit(path: string) {
      seen.add(path);
      active.set(path, stack.length);
      stack.push({ path, targets: graph.get(path)!.values() });
    }
    for (const start of graph.keys()) {
      if (seen.has(start)) continue;
      visit(start);
      while (stack.length) {
        const { path, targets } = stack.at(-1)!;
        const { value: next, done } = targets.next();
        if (done) {
          active.delete(path);
          stack.pop();
        } else if (active.has(next)) {
          return stack
            .slice(active.get(next))
            .map((node) => node.path)
            .concat(next);
        } else if (!seen.has(next)) visit(next);
      }
    }
    return [];
  }
  function cycleTrial(group: Cycle) {
    const trial = element("details", undefined, "review-trial");
    const results = element("div");
    const status = element("p");
    status.setAttribute("role", "status");
    status.tabIndex = -1;
    trial.append(
      element("summary", "依存を外すと、循環は解消する？"),
      element("p", "矢印の向きの参照をすべて外した場合を、この組の中で試します。コードは変更されません。"),
      status,
      results
    );
    detail.append(trial);
    const removed: [string, string][] = [];
    function update() {
      const members = new Set(group.files);
      const graph = new Map(
        group.files.map((path) => [
          path,
          new Set(
            fileByPath
              .get(path)!
              .dependencies.map((edge) => edge.definition.path)
              .filter((to) => members.has(to))
          ),
        ])
      );
      for (const [from, to] of removed) graph.get(from)!.delete(to);
      const loop = removed.length
        ? remainingLoop(graph)
        : group.example.map((edge) => edge.reference.path).concat(group.example.at(-1)!.definition.path);
      status.textContent = !removed.length
        ? "例の経路から外す向きを選んでください。"
        : loop.length
          ? "別の循環が残っています。続けて試せます。"
          : "この組の循環はすべて解消します。";
      status.className = !removed.length ? "" : loop.length ? "review-warning" : "review-ok";
      results.replaceChildren();
      function row(from: string, to: string, label: string, action: () => void) {
        const item = element("div", undefined, "review-trial-row");
        const control = button(label, () => {
          action();
          update();
          status.focus();
        });
        control.setAttribute("aria-label", from + " → " + to + " を" + label);
        item.append(element("code", from + " → " + to), control);
        results.append(item);
      }
      for (let index = 1; index < loop.length; index++) {
        const from = loop[index - 1],
          to = loop[index];
        row(from, to, "外す", () => removed.push([from, to]));
      }
      if (removed.length) {
        results.append(element("h4", "外した依存  ·  " + removed.length));
        removed.forEach(([from, to], index) => row(from, to, "戻す", () => removed.splice(index, 1)));
      }
    }
    trial.addEventListener("toggle", update, { once: true });
  }
  function symbolLink(other: SymbolId) {
    const target = symbols[other];
    if (functionIds.has(other)) return link(target.name, () => follow("functions", other));
    const item = element("div");
    item.append(element("code", target.test ?? target.name));
    if (target.site) item.append(" ", source(target.site));
    return item;
  }
  function renderFunction(id: SymbolId) {
    const symbol = symbols[id];
    detail.append(element("h3", symbol.name), source(symbol.site));
    codeAt(symbol.site);
    const impact = quality.functionSummary(id);
    if (gap(id)) {
      heading("テストやシナリオへの静的経路は見つかりません");
      detail.append(
        element(
          "p",
          measured(id)
            ? "今回の実測ではテストから呼ばれました。実行トレースから CLI 起動や静的解析で追えない参照を確認できます。"
            : "依存元を確認し、振る舞いを検証するテストがあるか調べてください。" +
                (scenarios ? "" : " API シナリオを含めるには --scenarios を指定します。")
        )
      );
    }
    function path(title: string, field: "next_test" | "next_scenario") {
      heading(title);
      const steps = element("ol", undefined, "review-path");
      let step: ReviewSymbol | undefined = symbol;
      while (step) {
        const row = element("li");
        row.append(element("code", step.test ?? step.name));
        if (step.site) row.append(source(step.site));
        steps.append(row);
        if (field === "next_scenario" && step.scenario) {
          steps.append(element("li", step.scenario, "review-ok"));
        }
        const next: SymbolId | undefined = step[field];
        step = next == null ? undefined : symbols[next];
      }
      detail.append(steps);
    }
    if (hasTest(id)) path("最も近いテスト", "next_test");
    if (hasApi(id)) path("最も近い API シナリオ", "next_scenario");
    if (!dependencies) {
      dependencies = new Map();
      for (const [index, node] of symbols.entries()) {
        for (const dependent of node.dependents) {
          if (!functionIds.has(dependent)) continue;
          if (!dependencies.has(dependent)) dependencies.set(dependent, []);
          dependencies.get(dependent)!.push(index);
        }
      }
    }
    quality.functionImpact(id, impact);
    related("直接の依存元", symbol.dependents, symbolLink);
    related("直接の依存先", dependencies.get(id) ?? [], symbolLink);
    const file = symbol.site && fileByPath.get(symbol.site.path);
    if (file) detail.append(link("このファイルの依存関係を見る", () => follow("files", file)));
  }
  function renderPair(pair: FilePair) {
    const { left, right, shared, left_changes: a, right_changes: b, percent, examples } = pair;
    detail.append(
      element("h3", "同時変更 " + shared + " 回  ·  " + percent + "%"),
      element("p", "どちらかを変更した " + (a + b - shared) + " コミットのうち、両方を変更した割合です。")
    );
    const bar = element("div", undefined, "review-bar");
    bar.style.paddingLeft = (100 * (a - shared)) / (a + b - shared) + "%";
    for (const value of [shared, b - shared]) {
      const segment = element("span");
      segment.style.flex = String(value);
      bar.append(segment);
    }
    detail.append(
      bar,
      element(
        "small",
        "左のみ " + (a - shared) + " 回  ·  両方 " + shared + " 回  ·  右のみ " + (b - shared) + " 回"
      )
    );
    for (const [label, path, total] of [
      ["左", left, a],
      ["右", right, b],
    ] as const) {
      const row = element("div");
      row.append(label + "  ", fileLink(path), "  変更 " + total + " 回");
      detail.append(row);
    }
    heading("静的な参照との関係");
    compareFiles(left, right, detail);
    heading("一緒に変更したコミット");
    detail.append(
      element("pre", examples.map((hash) => "git show " + hash.slice(0, 12)).join("\n"), "review-code")
    );
  }
  function renderDetail<T>(spec: ReviewView<T>, item?: T) {
    detail.replaceChildren();
    if (previous) detail.append(button("← 前の項目", goBack));
    if (spec.setup) {
      const [title, body, example] = spec.setup;
      detail.append(element("h3", title), element("p", body), element("pre", example, "review-code"));
    } else if (view === "pairs" && !history) {
      detail.append(
        element("h3", "変更履歴を加える"),
        element("p", "Git の履歴を使うと、直接参照がないファイルの間にも変更の偏りを探せます。"),
        element("pre", "cargo pion space --scip target/pion/index.scip --history 100", "review-code")
      );
    } else if (item == null) {
      const empty =
        !spec.items.length && spec.empty
          ? spec.empty
          : view === "cycles" && !cycles.length
            ? "解析できた範囲にファイル間の循環はありません。"
            : view === "pairs" && !pairs.length
              ? "指定した履歴内で、同時変更が条件を満たす組はありません。"
              : "条件に一致する項目がありません。";
      detail.append(element("p", empty));
    } else {
      spec.detail(item);
    }
    detail.scrollTop = 0;
  }
}
