// Neighborhoods use the same function, job, resource and history IDs as
// the rest of the review. External model data is never executed or fetched.
function pionSimilarity({
  insights,
  element,
  button,
  link,
  source,
  detail,
  follow,
  symbolLink,
  where,
  fnName,
  title,
  line,
  join,
}: SimilarityUI): ReviewView<SymbolId> {
  const { symbols, quality: q } = insights;
  const sim = q.similarity,
    model = sim.embeddings.model;
  type Neighbor = { other: SymbolId; p: SimilarityPair };
  type Selection = { axis: Axis; multiple: boolean; other?: SymbolId };
  const axes: Record<Axis, [string, string]> = {
    structure: ["参照構造", "共通の参照元と参照先を比較します。多くの関数に現れる参照ほど重みが小さくなります。"],
    data: ["データ", "同じ定義に解決できたフィールドや、特定できた外部入力を比較します。"],
    tests: [
      "テスト",
      "静的な経路で到達するテストを比較します。" +
        sim.test_limit +
        " 件を超えた " +
        sim.test_overflow +
        " 関数はこの軸では測定していません。",
    ],
    specification: [
      "仕様",
      "不変条件があり、入力を確認できた検証ジョブを比較します。" +
        (q.checks.length ? "" : "--checks で追加できます。"),
    ],
    history: [
      "変更履歴",
      "候補の関数を含むファイル同士の同時変更です。同じファイル内の関数同士では測れません。" +
        (insights.history ? "" : "--history で追加できます。"),
    ],
    meaning: [
      "意味",
      model
        ? "モデル " +
          model +
          " の埋め込み（" +
          sim.embeddings.dimensions +
          " 次元）。負の類似度では距離が 1 を超えます。"
        : "埋め込みは未指定です。--embeddings でこの版の関数に対応するベクトルを読み込めます。",
    ],
  };
  const axisKeys = Object.keys(axes) as Axis[];
  const ids = Object.keys(q.design.profiles).map(Number);
  const selections = new Map<SymbolId, Selection>();
  const rows = new Map<SymbolId, Neighbor[]>(ids.map((id) => [id, []]));
  for (const p of sim.pairs) {
    rows.get(p.left)!.push({ other: p.right, p });
    rows.get(p.right)!.push({ other: p.left, p });
  }
  function neighbors(id: SymbolId) {
    return rows.get(id) ?? [];
  }
  function measured(value: number | null, axis: Axis): value is number {
    return value != null && (axis === "meaning" || value > 0);
  }
  function ranked(id: SymbolId, axis: Axis) {
    return neighbors(id)
      .flatMap((entry) => {
        const value = entry.p.scores[axis];
        return measured(value, axis) ? [{ ...entry, value }] : [];
      })
      .sort((a, b) => b.value - a.value || a.other - b.other);
  }
  // Only sort candidates for the selected function and axis.
  const best = new Map(
    ids.map((id) => [id, neighbors(id).reduce((max, { p }) => Math.max(max, p.scores.structure ?? 0), 0)])
  );
  ids.sort((a, b) => best.get(b)! - best.get(a)! || neighbors(b).length - neighbors(a).length || a - b);
  const number = (n: number | null) => (n == null ? "未測定" : n.toFixed(3));
  const ref = {
    reference: "共通の参照先",
    caller: "共通の参照元",
    resource: "同じデータ",
    test: "共通のテスト",
    check: "同じ検証ジョブ",
  };
  function evidence({ kind, id }: SharedFeature) {
    const row = element("div", undefined, "near-evidence");
    row.append(element("small", ref[kind]));
    if (kind === "resource") {
      const r = q.design.resources[id];
      row.append(link(r.name, () => follow("resources", r)));
    } else if (kind === "check") {
      const job = q.checks[id];
      row.append(link(job.id, () => follow("checks", job)));
    } else {
      row.append(symbolLink(id));
    }
    return row;
  }
  function explain(panel: HTMLElement, entry: Neighbor, axis: Axis) {
    const { p, other } = entry;
    panel.replaceChildren();
    panel.append(
      join(
        [
          source(symbols[other].site),
          link("この関数を基準にする", () => follow("similarity", other)),
          link("テスト経路", () => follow("functions", other)),
        ],
        "  ·  "
      )
    );
    // Put evidence for the selected axis first, with its actual source links.
    const kinds = {
      reference: "structure",
      caller: "structure",
      resource: "data",
      test: "tests",
      check: "specification",
    };
    const relevant = (item: SharedFeature) => kinds[item.kind] === axis;
    if (p.history_pair != null && insights.history) {
      const item = insights.history.pairs[p.history_pair];
      panel.append(link("2 ファイルが同時に変わった " + item.shared + " コミット", () => follow("pairs", item)));
    }
    if (p.scores.meaning != null) panel.append(element("p", "埋め込みのモデル  ·  " + model));
    for (const item of p.shared.filter(relevant)) panel.append(evidence(item));
    const matrix = element("dl", undefined, "near-matrix");
    for (const key of axisKeys) {
      const [label] = axes[key];
      const cell = element("div", undefined, key === axis ? "near-selected" : "");
      cell.append(element("dt", label), element("dd", number(p.scores[key])));
      matrix.append(cell);
    }
    panel.append(element("h4", "軸ごとの類似度  ·  1 に近いほど似ている"), matrix);
    for (const item of p.shared.filter((item) => !relevant(item))) panel.append(evidence(item));
    const total = (["structure", "data", "tests", "specification"] as const).reduce(
      (n, k) => n + (p.shared_counts[k] ?? 0),
      0
    );
    if (total > p.shared.length) panel.append(element("small", "共通点の例は種類ごとに最大 3 件です。"));
  }
  function render(id: SymbolId) {
    const saved = selections.get(id);
    title(fnName(id));
    detail.append(join([source(symbols[id].site), link("テスト経路", () => follow("functions", id))], "  ·  "));
    const controls = element("div", undefined, "review-actions near-axes");
    controls.setAttribute("role", "group");
    controls.setAttribute("aria-label", "距離を測る軸");
    const note = element("p"),
      matches = element("div", undefined, "near-ranking");
    const panel = element("section", undefined, "near-comparison");
    panel.id = "near-comparison";
    panel.setAttribute("aria-live", "polite");
    const command = element("code", undefined, "near-command");
    const choices = new Map<Axis, HTMLButtonElement>();
    const minimum = button("共通点が 2 件以上", () => {
      multiple = !multiple;
      choose(active);
    });
    let active: Axis,
      multiple = saved?.multiple ?? false;
    function choose(axis: Axis, restore?: SymbolId) {
      active = axis;
      selections.set(id, { axis, multiple });
      const strict = multiple && axis !== "meaning";
      minimum.hidden = axis === "meaning";
      minimum.setAttribute("aria-pressed", String(strict));
      for (const [key, b] of choices) b.setAttribute("aria-pressed", String(key === axis));
      note.textContent = axes[axis][1];
      const flags: Partial<Record<Axis, string>> = {
        history: " --history " + (insights.history?.inspected || 100),
        specification: " --checks CHECKS.toml",
        meaning: " --embeddings VECTORS.json",
      };
      command.textContent =
        "cargo pion insights --scip target/pion/index.scip --near " +
        id +
        " --axis " +
        axis +
        (strict ? " --min-shared 2" : "") +
        (flags[axis] ?? "");
      const candidates = ranked(id, axis).filter((e) => !strict || (e.p.shared_counts[axis] ?? 0) >= 2);
      matches.replaceChildren();
      if (!candidates.length) {
        matches.append(
          element(
            "p",
            strict
              ? "共通点が 2 件以上の候補はありません。絞り込みを解除するか、同じ索引で全関数を検索できます。"
              : "この軸で表示できる候補はありません。別の軸を選ぶか、同じ索引で全関数を検索できます。"
          )
        );
        return;
      }
      matches.append(element("small", "距離が小さい順  ·  0 に近いほど特徴が似ている"));
      const initial = Math.max(
        0,
        candidates.findIndex((e) => e.other === restore)
      );
      let selected: HTMLButtonElement | undefined;
      function inspect(entry: Neighbor, b: HTMLButtonElement) {
        const switching = selected && selected !== b;
        selected?.setAttribute("aria-pressed", "false");
        selected = b;
        b.setAttribute("aria-pressed", "true");
        selections.set(id, { axis, multiple, other: entry.other });
        panel.setAttribute("aria-labelledby", b.id);
        explain(panel, entry, axis);
        b.after(panel);
        if (switching) b.scrollIntoView({ block: "nearest" });
      }
      let shown = 0;
      const next = button("さらに表示", expand);
      function expand() {
        next.remove();
        const end = Math.max(shown + sim.neighbors_per_axis, initial + 1);
        for (const entry of candidates.slice(shown, end)) {
          const { value } = entry;
          const b = button("", () => inspect(entry, b), "near-choice");
          const bar = element("span", undefined, "near-bar");
          bar.setAttribute("aria-hidden", "true");
          const fill = element("span");
          fill.style.width = (axis === "meaning" ? (1 + value) / 2 : value) * 100 + "%";
          bar.append(fill);
          b.id = "near-function-" + entry.other;
          b.setAttribute("aria-controls", panel.id);
          b.setAttribute("aria-pressed", "false");
          b.append(element("span", fnName(entry.other)), element("strong", "距離 " + number(1 - value)), bar);
          const count = entry.p.shared_counts[axis];
          const relation = entry.p.direct ? "直接参照あり" : "直接参照なし";
          b.append(element("small", (count == null ? "" : "共通 " + count + " 件  ·  ") + relation));
          matches.append(b);
          if (shown === initial) inspect(entry, b);
          shown++;
        }
        if (shown < candidates.length) matches.append(next);
      }
      expand();
    }
    for (const key of axisKeys) {
      const [label] = axes[key];
      const b = button(label, () => choose(key));
      b.dataset.axis = key;
      controls.append(b);
      choices.set(key, b);
    }
    controls.append(minimum);
    detail.append(controls, note, matches);
    choose(
      saved?.axis ??
        axisKeys.find((key) => neighbors(id).some(({ p }) => measured(p.scores[key], key))) ??
        "structure",
      saved?.other
    );
    line(
      "概要は各関数から各軸の上位 " +
        sim.neighbors_per_axis +
        " 件を集めたものです。履歴は候補の補足に使います。全件を比較する場合は、同じ索引と入力を指定してください。"
    );
    if (sim.common_features || sim.embeddings.restricted)
      line(
        "大規模な特徴の一部は候補探しから除外しました。全件比較には --near を使用してください。",
        "review-warning"
      );
    detail.append(command);
  }
  return {
    items: ids,
    unit: "関数",
    placeholder: "関数・ファイルで検索",
    paths: (id) => [where(id)],
    search: fnName,
    options: [
      ["all", "すべての関数"],
      ["indirect", "直接参照のない候補あり"],
      ["across", "別ファイルに候補あり"],
      ["empty", "候補なし"],
    ],
    accept: (id, mode) =>
      mode === "all" ||
      (mode === "empty" && !neighbors(id).length) ||
      (mode === "across" && neighbors(id).some((e) => where(e.other) !== where(id))) ||
      (mode === "indirect" && neighbors(id).some((e) => !e.p.direct)),
    row: (id) => [
      fnName(id),
      where(id) + ":" + symbols[id].site?.line,
      neighbors(id).length + " 候補  ·  直接参照なし " + neighbors(id).filter((e) => !e.p.direct).length + " 件",
    ],
    detail: render,
    empty: "解析できた本番関数がありません。",
    note: "距離は 1 − コサイン類似度。未測定は比較する材料が足りない状態です。類似度だけで品質の合否やテストの省略は決めません。",
  };
}
