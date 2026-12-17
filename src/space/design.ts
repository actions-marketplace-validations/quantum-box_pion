// Review-only relationships. Views share one object graph and use the same
// back stack as the source browser. All repository and model text is text.
function pionDesign({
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
}: DesignUI) {
  const { symbols, quality: q } = insights;
  const { modules, resources, unresolved, groups, connections, packages, profiles, large_resources } = q.design;
  const moduleMap = new Map(modules.map((m) => [m.path, m]));
  const kinds = { field: "フィールド", file: "ファイル", environment: "環境変数", unresolved: "未解決" };
  const modes = {
    read: "読み取り",
    write: "書き込み",
    update: "読み書き",
    borrow_mut: "可変借用",
    receiver: "メソッドの呼び出し先",
  };
  const origins = {
    reviewed: "人の判断",
    model: "AI の提案",
    name: "名前の一致",
    body: "同じ処理",
    data: "データの読み書き",
  };
  const isWrite = (a: ResourceAccess) => a.mode === "write" || a.mode === "update";
  const isRead = (a: ResourceAccess) => a.mode === "read" || a.mode === "update";
  const uncertain = (a: ResourceAccess) => !isWrite(a) && !isRead(a);
  const uses = (r: DataResource) => [...new Set(r.uses.map((a) => a.function))];
  const paths = (r: DataResource) => [...new Set(uses(r).map(where))];
  const cohesion = (m: DesignModule) => (m.cohesion_percent == null ? "対象外" : m.cohesion_percent + "%");
  const implicit = (c: Connection) => !c.left_uses_right && !c.right_uses_left;
  const history = (c: Connection) => (c.history_pair == null ? null : insights.history?.pairs[c.history_pair]);
  const evidenceText = (c: Connection) =>
    [
      c.left_uses_right && c.right_uses_left ? "相互参照" : implicit(c) ? "直接参照なし" : "直接参照あり",
      c.shared_resources.length && "共有 " + c.shared_resources.length + " 件",
      c.observed_calls && "実測 " + c.observed_calls + " 回",
      history(c) && "同時変更 " + history(c)?.shared + " 回",
    ]
      .filter(Boolean)
      .join("  ·  ");
  const pairLink = (c: Connection) => link(evidenceText(c), () => follow("connections", c));
  const resourceLink = (r: DataResource) => link(r.name, () => follow("resources", r));
  const groupLink = (g: Responsibility) => link(g.label + " · " + origins[g.origin], () => follow("groups", g));
  const allResources = [
    ...resources,
    ...unresolved.map((a): DataResource => ({ name: a.member, kind: "unresolved", uses: [a] })),
  ];
  const allPairs = [...connections].sort(
    (a, b) =>
      Number(implicit(b)) - Number(implicit(a)) ||
      b.shared_resources.length - a.shared_resources.length ||
      b.observed_calls - a.observed_calls
  );
  const perFile = new Map<string, Connection[]>();
  const perFunction = new Map<SymbolId, DataResource[]>();
  const perMember = new Map<SymbolId, Responsibility[]>();
  function index<K, T>(map: Map<K, T[]>, key: K, item: T) {
    const entries = map.get(key);
    if (entries) entries.push(item);
    else map.set(key, [item]);
  }
  for (const c of allPairs) {
    index(perFile, c.left, c);
    index(perFile, c.right, c);
  }
  for (const r of allResources) for (const id of uses(r)) index(perFunction, id, r);
  for (const g of groups) for (const id of g.members) index(perMember, id, g);
  function actionsFor(path: string, container: HTMLElement, id?: SymbolId) {
    const module = moduleMap.get(path);
    const ids = id == null ? (module?.components.flat() ?? []) : [id];
    const data = new Set(ids.flatMap((i) => perFunction.get(i) ?? []));
    const roles = new Set(ids.flatMap((i) => perMember.get(i) ?? []));
    const pairs = perFile.get(path) ?? [];
    actions(container, [
      ["関数の距離", "similarity", ids.find((i) => profiles[i]), id == null ? path : ""],
      ["凝集と結合", "modules", module],
      ["データ共有 " + data.size, "resources", [...data][0], id == null ? path : fnName(id)],
      ["責務と規則 " + roles.size, "groups", [...roles][0], id == null ? path : fnName(id)],
      ["結合の根拠 " + pairs.length, "connections", pairs[0], path],
    ]);
  }
  function renderModule(m: DesignModule) {
    title(m.path);
    const ids = m.components.flat(),
      pairs = perFile.get(m.path) ?? [];
    const clusters = [...m.components].sort((a, b) => b.length - a.length);
    const external = pairs.filter(implicit);
    figures([
      ["凝集度", cohesion(m)],
      ["依存先", m.outgoing],
      ["依存元", m.incoming],
      ["波及するファイル", m.impact + (m.truncated ? "+" : "")],
    ]);
    line(
      ids.length +
        " 関数が " +
        clusters.length +
        " 組に分かれます。" +
        (ids.length === 1
          ? "1 関数では凝集度を計算しません。"
          : "内部参照か同じフィールドの利用で、間接的につながる関数も同じ組に含めます。")
    );
    const mean = m.structural_similarity_percent == null ? "未測定" : m.structural_similarity_percent + "%";
    line(
      "参照構造の平均類似度 " +
        mean +
        "  ·  " +
        m.vector_functions +
        " / " +
        ids.length +
        " 関数を測定。参照元・参照先の似ている度合いを、比較可能な全ペアで平均します。"
    );
    const strip = element("div", undefined, "design-clusters");
    strip.setAttribute("aria-hidden", "true");
    clusters.forEach((c) => {
      const part = element("span");
      part.style.flex = c.length + " 1 0";
      part.title = c.length + " 関数";
      strip.append(part);
    });
    detail.append(strip);
    figures([
      ["pub 関数", m.exposed],
      ["他ファイルのフィールド", m.foreign_fields],
      ["静的テスト経路なし", m.untested],
      ["直接参照のない組", external.length],
    ]);
    const controls = element("div", undefined, "review-actions");
    actions(controls, [
      ["関数の距離", "similarity", ids[0], m.path],
      ["参照の内訳", "files", fileByPath.get(m.path)],
      ["テストまでの経路", "functions", ids[0], m.path],
      ["結合の根拠", "connections", pairs[0], m.path],
    ]);
    detail.append(controls);
    const pkg = packages.find((p) => p.name === m.package);
    if (pkg) {
      heading("Rust の検証範囲  ·  " + pkg.name);
      line(
        "ワークスペース内の直接依存 " +
          pkg.dependencies.length +
          " 件  ·  このパッケージに依存する側 " +
          pkg.affected.length +
          " 件"
      );
      if (pkg.affected.length) line(pkg.affected.join("  ·  "));
      line(
        "Cargo のローカル依存から見た波及候補です。実行する検査とテストは cargo pion verify で変更ごとに確認できます。"
      );
    }
    related(
      "確認済みの責務",
      groups.filter((g) => m.roles.includes(g.id)),
      groupLink
    );
    related("関数のまとまり", clusters, (cluster) => {
      const block = element("div", undefined, "design-access");
      block.append(
        element(
          "small",
          cluster.length + " 関数  ·  分岐数 " + cluster.reduce((n, id) => n + profiles[id].complexity - 1, 0)
        )
      );
      if (cluster.length > 8) related("含まれる関数", cluster, symbolLink, block);
      else block.append(join(cluster.map(symbolLink), "  ·  "));
      return block;
    });
    related("直接参照のない相手", external, (c) =>
      join([file(c.left === m.path ? c.right : c.left), pairLink(c)], "  ·  ")
    );
  }

  function renderResource(r: DataResource) {
    title(r.name);
    line(kinds[r.kind] + "  ·  " + uses(r).length + " 関数  ·  " + paths(r).length + " ファイル");
    if (r.field != null) detail.append(source(symbols[r.field].site));
    if (r.target) detail.append(file(r.target));
    if (r.kind === "unresolved")
      line("索引の定義と一意に対応しないため、他の同名フィールドと結び付けていません。", warning);
    const writers = r.uses.filter(isWrite),
      readers = r.uses.filter(isRead),
      indirect = r.uses.filter(uncertain);
    figures([
      ["書く箇所", writers.length],
      ["読む箇所", readers.length],
      ["変更の可能性", indirect.length],
    ]);
    if (writers.length && readers.length)
      line("書き込み側から読み取り側への影響を調べられます。実行順や同一インスタンスへのアクセスは未確認です。");
    function site(a: ResourceAccess) {
      const location = { path: where(a.function), line: a.line };
      const block = element("div", undefined, "design-access");
      block.append(element("small", modes[a.mode]), symbolLink(a.function), "  ·  ", source(location));
      codeAt(location, block);
      return block;
    }
    related("書き込み側", writers, site);
    related("読み取り側", readers, site);
    related("変更するか判定できない箇所", indirect, site);
  }

  function renderPair(c: Connection) {
    title("結合の根拠");
    detail.append(join([file(c.left), file(c.right)], "  ⇄  "));
    line(evidenceText(c));
    if (implicit(c))
      line("参照グラフに直接の辺がない組です。共有する規則や、同じ変更を必要とする理由を調べてください。", warning);
    const showReferences = (from: string, to: string) => {
      const edges = fileByPath.get(from)?.dependencies.filter((e) => e.definition.path === to) ?? [];
      related(from + " → " + to, edges, (e) => evidence(e));
    };
    if (c.left_uses_right) showReferences(c.left, c.right);
    if (c.right_uses_left) showReferences(c.right, c.left);
    related(
      "共有するデータ",
      c.shared_resources.map((i) => resources[i]),
      resourceLink
    );
    const h = history(c);
    if (h) detail.append(link("同時変更 " + h.shared + " 回の履歴", () => follow("pairs", h)));
    if (c.observed_calls && q.trace) {
      const links = q.trace.links.filter(
        (l) =>
          l.hits &&
          ((where(l.caller) === c.left && where(l.callee) === c.right) ||
            (where(l.caller) === c.right && where(l.callee) === c.left))
      );
      related("実測した呼び出し", links, (l) =>
        link(fnName(l.caller) + " → " + fnName(l.callee) + " · " + l.hits + " 回", () => follow("trace", l))
      );
    }
  }

  // Store review decisions in this page until exported. Retain unrelated
  // reviewed groups, including their original path selectors and exceptions.
  const decisions = new Map<string, Decision>();
  for (const g of groups) if (g.decision) decisions.set(g.id, g.decision);
  function toml() {
    if (!decisions.size) return "groups = []\n";
    const str = (s: string) => JSON.stringify(s).replace(/\x7f/g, "\\u007f");
    return [...decisions.values()]
      .map((g) => {
        const entry = ["[[groups]]", "id = " + str(g.id), "label = " + str(g.label), "reason = " + str(g.reason)];
        if (g.reject) entry.push("reject = true");
        else {
          entry.push("members = [");
          for (const { path, symbol } of g.members) {
            entry.push("  { path = " + str(path) + (symbol ? ", symbol = " + str(symbol) : "") + " },");
          }
          entry.push("]");
        }
        return entry.join("\n") + "\n";
      })
      .join("\n");
  }
  let changed = false;
  function renderGroup(g: Responsibility) {
    title(g.label);
    line(
      origins[g.origin] +
        (g.rejected
          ? "  ·  却下済み"
          : "  ·  " + g.members.length + " 関数  ·  " + new Set(g.members.map(where)).size + " ファイル")
    );
    if (g.origin === "name") line("関数名に共通する語が含まれます。実装やデータも確認してください。");
    else if (g.origin === "data")
      line("同じデータを読み書きします。どこで値を変更し、どこまで同じ規則を守る必要があるか確認してください。");
    else if (g.origin === "body")
      line("本体の Rust トークンが一致します。同じ規則を実装しているか確認してください。");
    else line(g.reason);
    if (g.origin !== "reviewed") line("未確認の候補です。テストの選定や合否には使いません。", warning);
    const cross = q.design.domain_links.filter((l) => l.from === g.id || l.to === g.id);
    related("他の責務との参照", cross, (l) => {
      const role = (id: string) => groupLink(groups.find((group) => group.id === id)!);
      const block = element("div", undefined, "design-access");
      block.append(
        join([role(l.from), role(l.to)]),
        element("small", l.references + " 組の参照  ·  代表例"),
        join([symbolLink(l.caller), symbolLink(l.callee)])
      );
      return block;
    });
    related("解決できない指定", g.unresolved, (t) => element("code", t, warning));
    const form = element("div", undefined, "design-decision");
    const pending = decisions.get(g.id);
    const field = (label: string, initial: string) => {
      const row = element("label", label),
        input = element("input");
      input.type = "text";
      input.value = initial;
      row.append(input);
      form.append(row);
      return input;
    };
    const name = field("責務・規則の名前", pending?.label ?? g.label);
    const reason = field("判断の理由", pending?.reason ?? "");
    const members = element("fieldset");
    members.append(element("legend", "判断に含める関数"));
    const choices = g.members.map((id) => {
      const check = element("input"),
        row = element("label");
      check.type = "checkbox";
      check.checked =
        !pending ||
        pending.members === g.decision?.members ||
        pending.members.some((m) => m.path === where(id) && m.symbol === fnName(id));
      row.append(check, fnName(id) + "  ·  " + where(id));
      members.append(row);
      return { check, id };
    });
    if (choices.length) form.append(members);
    const status = element("p"),
      controls = element("div", undefined, "review-actions");
    status.setAttribute("role", "status");
    const preview = element("details"),
      content = element("pre");
    preview.append(element("summary", "保存する TOML を確認"), content);
    function refresh() {
      const available = changed || decisions.size > 0;
      preview.hidden = !available;
      download.disabled = !available;
      remove.disabled = !decisions.has(g.id);
      content.textContent = available ? toml() : "";
    }
    function decide(reject: boolean) {
      if (!name.value.trim() || !reason.value.trim()) {
        status.textContent = "名前と判断の理由を入力してください。";
        return;
      }
      const selected = choices
        .filter((o) => o.check.checked)
        .map(({ id }) => ({ path: where(id), symbol: fnName(id) }));
      if (!reject && !selected.length) {
        status.textContent = "関数を選んでください。";
        return;
      }
      // Preserve directory-based selectors when editing only a label or reason.
      const members = !reject && g.decision && selected.length === choices.length ? g.decision.members : selected;
      decisions.set(g.id, { id: g.id, label: name.value.trim(), reason: reason.value.trim(), reject, members });
      status.textContent = (reject ? "却下" : "確認") + "を記録しました。TOML を保存し、次の解析で反映できます。";
      changed = true;
      refresh();
    }
    const remove = button("判断を取り消す", () => {
      decisions.delete(g.id);
      changed = true;
      status.textContent = "保存内容からこの判断を外しました。";
      refresh();
    });
    const download = button("判断を TOML で保存", () => {
      const href = URL.createObjectURL(new Blob([toml()], { type: "text/plain;charset=utf-8" }));
      const a = element("a");
      a.href = href;
      a.download = "responsibilities.toml";
      a.click();
      setTimeout(() => URL.revokeObjectURL(href), 1000);
    });
    refresh();
    if (choices.length) controls.append(button("確認して記録", () => decide(false)));
    controls.append(
      button("却下を記録", () => decide(true)),
      remove,
      download
    );
    form.append(
      controls,
      status,
      preview,
      element(
        "small",
        "記録はこのページを閉じるまで保持します。保存したファイルを --responsibilities で指定してください。"
      )
    );
    detail.append(form);
    related("関係する定義", g.members, (id) => join([symbolLink(id), source(symbols[id].site)], "  ·  "));
  }

  const labels: Record<string, string> = {
    complexity: "分岐の複雑さ",
    static_witnesses: "静的テスト経路（最大2件）",
    observed_tests: "観測テスト",
    direct_dependents: "直接の依存元",
    public_api: "pub 宣言",
    fan_out: "依存先",
    fan_in: "依存元",
    public_functions: "pub 関数",
    foreign_fields: "他ファイルのフィールド",
    components: "関数のまとまり",
    domain_references: "責務間の参照",
    responsibilities: "確認済みの責務",
    affected_files: "波及ファイル",
    cohesion_percent: "凝集度（%）",
    structural_similarity_percent: "参照構造の平均類似度（%）",
    matching_bodies: "同じ処理の数",
    policy_violations: "ルール違反",
    policy_present: "ルールの有無",
    invariant_unchanged: "不変条件の維持",
    boundary_unchanged: "依存ルールの維持",
    boundary_matched: "依存ルールの対象あり",
    verification_input: "検証入力の維持",
    verification_input_moved: "検証入力の移動",
    verification_input_resolved: "検証入力の解決",
    new_complexity: "追加された関数の複雑さ",
  };
  function renderTrend(step: Period) {
    if (!step.quality) return;
    const options = {
      untested: "静的テスト経路なし",
      disconnected: "複数のまとまりを持つファイル",
      shared_bodies: "同じ処理の組",
      public_functions: "pub 関数",
      mixed_roles: "複数の責務を持つファイル",
      violations: "ルール違反",
      survivors: "検出されなかった変異",
      functions: "解析した本番関数",
      unmatched: "構文と未照合",
    };
    const trend = element("div", undefined, "design-trend");
    const label = element("label", "設計品質の推移"),
      select = element("select"),
      bars = element("section");
    for (const [key, text] of Object.entries(options)) select.add(new Option(text, key));
    label.append(select);
    trend.append(label, bars);
    function draw() {
      const key = select.value as keyof typeof options;
      bars.replaceChildren();
      const max = Math.max(1, ...q.timeline.map((s) => s.quality?.[key] ?? 0));
      for (const s of q.timeline) {
        const row = element("div"),
          value = s.quality?.[key],
          bar = element("meter");
        bar.max = max;
        bar.value = value ?? 0;
        bar.setAttribute("aria-label", s.label + " · " + options[key]);
        row.append(
          s === step ? element("span", s.label) : link(s.label, () => follow("timeline", s)),
          value == null ? element("small", "記録なし") : bar,
          element("strong", value ?? "—")
        );
        bars.append(row);
      }
    }
    select.onchange = draw;
    draw();
    detail.append(trend);
  }

  function timeline(step: Period) {
    const d = step.delta;
    if (!d) return renderTrend(step);
    const change = (c: MetricChange) => {
      const block = element("div", undefined, "design-access");
      const label = labels[c.metric] ?? c.metric;
      block.append(
        element(
          "strong",
          label + "  " + c.before + " → " + c.after,
          c.direction === "regression" ? warning : c.direction === "improvement" ? ok : ""
        )
      );
      const target = moduleMap.get(c.subject);
      const group = groups.find((g) => g.id === c.subject);
      const current = step === q.timeline.at(-1);
      const destination = target
        ? link(c.subject, () => follow("modules", target))
        : group
          ? groupLink(group)
          : current && c.site
            ? source(c.site)
            : null;
      block.append(element("small", c.subject));
      if (destination) block.append(destination);
      if (current && c.metric === "domain_references") {
        const [from, to] = c.subject.split(" → ");
        const roles = [from, to].map((id) => groups.find((g) => g.id === id)).filter((g) => g !== undefined);
        block.append(join(roles.map(groupLink), " → "));
        const witness = q.design.domain_links.find((e) => e.from === from && e.to === to);
        if (witness) block.append(join([symbolLink(witness.caller), symbolLink(witness.callee)], " → "));
      }
      return block;
    };
    const count = (direction: string) => d.changes.filter((c) => c.direction === direction).length;
    if (d.comparable)
      line(
        ["品質基準に抵触 " + count("regression"), "判断が必要 " + count("review"), "改善 " + count("improvement")]
          .map((text) => text + " 件")
          .join(" · "),
        count("regression") ? warning : ok
      );
    for (const [direction, label] of [
      ["regression", "品質基準に抵触"],
      ["improvement", "改善した指標"],
      ["review", "判断が必要な変化"],
    ]) {
      related(
        label,
        d.changes.filter((c) => c.direction === direction),
        change
      );
    }
    if (!d.changes.length && d.comparable) line("設計指標に変化はありません。", ok);
    if (!d.comparable)
      line(
        "設計品質の判定は保留です。前後のコードを照合できた関数がありません。比較元の記録、索引と移動した定義を確認してください。",
        warning
      );
    else line("前後のソースを比較できた関数  ·  " + d.profiles_compared + " 件");
    line(
      "照合できなかった関数  ·  前 " +
        d.unmatched_before +
        " 件  ·  後 " +
        d.unmatched_after +
        " 件。追加・削除や同名の定義も含みます。"
    );
    renderTrend(step);
  }

  const views: DesignViews = {
    similarity: pionSimilarity({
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
    }),
    modules: {
      items: [...modules].sort((a, b) => b.components.length - a.components.length || b.outgoing - a.outgoing),
      unit: "ファイル",
      placeholder: "ファイル・関数・パッケージで検索",
      paths: (m) => [m.path],
      search: (m) => [m.package, ...m.components.flat().map(fnName)].join(" "),
      options: [
        ["all", "すべてのファイル"],
        ["split", "まとまりが複数"],
        ["mixed", "確認済みの責務が複数"],
        ["foreign", "他ファイルのフィールドを利用"],
        ["gaps", "静的テスト経路なしを含む"],
      ],
      accept: (m, mode) =>
        mode === "all" ||
        (mode === "split" && m.components.length > 1) ||
        (mode === "mixed" && m.roles.length > 1) ||
        (mode === "foreign" && m.foreign_fields > 0) ||
        (mode === "gaps" && m.untested > 0),
      row: (m) => [
        m.path,
        m.package + "  ·  凝集度 " + cohesion(m) + "  ·  " + m.components.length + " 組",
        "依存先 " + m.outgoing + "  ·  依存元 " + m.incoming + "  ·  波及 " + m.impact + (m.truncated ? "+" : ""),
      ],
      detail: renderModule,
      note: "凝集度は同じファイルの本番関数の全ペアに対し、同じ組に入る割合です。独立した処理を分けるべきかは、責務と使われ方も合わせて判断してください。",
    },
    resources: {
      items: [...allResources].sort(
        (a, b) => Number(b.uses.some(isWrite)) - Number(a.uses.some(isWrite)) || b.uses.length - a.uses.length
      ),
      unit: "件",
      placeholder: "フィールド・ファイル・関数で検索",
      paths,
      search: (r) => [r.name, ...uses(r).map(fnName)].join(" "),
      options: [
        ["all", "すべて"],
        ["writers", "書き込みあり"],
        ["shared", "複数の関数が利用"],
        ...Object.entries(kinds),
      ],
      accept: (r, mode) =>
        mode === "all" ||
        mode === r.kind ||
        (mode === "writers" && r.uses.some(isWrite)) ||
        (mode === "shared" && uses(r).length > 1),
      row: (r) => [
        r.name,
        kinds[r.kind] + "  ·  " + uses(r).length + " 関数  ·  " + paths(r).length + " ファイル",
        r.kind === "unresolved"
          ? where(r.uses[0].function) + ":" + r.uses[0].line
          : "書く " +
            r.uses.filter(isWrite).length +
            "  ·  読む " +
            r.uses.filter(isRead).length +
            "  ·  変更の可能性 " +
            r.uses.filter(uncertain).length,
        r.kind === "unresolved" ? warning : "",
      ],
      detail: renderResource,
      note: "定義の一致を確認できたフィールドと、静的に特定できた外部入力が対象です。未解決のアクセスは別々に表示します。",
    },
    connections: {
      items: allPairs,
      unit: "組",
      placeholder: "ファイル・共有データで検索",
      paths: (c) => [c.left, c.right],
      search: (c) => c.shared_resources.map((i) => resources[i].name).join(" "),
      options: [
        ["all", "すべて"],
        ["implicit", "直接参照なし"],
        ["data", "データを共有"],
        ["runtime", "実測あり"],
        ["cochange", "同時変更あり"],
      ],
      accept: (c, mode) =>
        mode === "all" ||
        (mode === "implicit" && implicit(c)) ||
        (mode === "data" && c.shared_resources.length > 0) ||
        (mode === "runtime" && c.observed_calls > 0) ||
        (mode === "cochange" && c.history_pair != null),
      row: (c) => [c.left, c.right, evidenceText(c)],
      detail: renderPair,
      note:
        "直接参照・共有データ・テスト実行・同時変更を照合しています。同時変更だけで因果関係は判断できません。" +
        (large_resources
          ? "33 ファイル以上で使うデータ " + large_resources + " 件はデータ共有で確認できます。"
          : ""),
    },
    groups: {
      items: groups,
      unit: "件",
      placeholder: "責務・理由・関数で検索",
      paths: (g) => g.members.map(where),
      search: (g) => [g.id, g.label, g.reason, ...g.unresolved, ...g.members.map(fnName)].join(" "),
      options: [
        ["all", "すべて"],
        ...Object.entries(origins),
        ["rejected", "却下済み"],
        ["unresolved", "解決できない指定"],
      ],
      accept: (g, mode) =>
        mode === "all" ||
        mode === g.origin ||
        (mode === "rejected" && g.rejected) ||
        (mode === "unresolved" && g.unresolved.length > 0),
      row: (g) => [
        g.label,
        g.id,
        origins[g.origin] +
          "  ·  " +
          (g.rejected ? "却下済み" : g.members.length + " 関数") +
          (g.unresolved.length ? "  ·  未解決 " + g.unresolved.length : ""),
        g.unresolved.length ? warning : "",
      ],
      detail: renderGroup,
      setup: !groups.length && [
        "責務を定義する",
        "対象のファイルや関数、判断の理由を TOML に記録できます。",
        '[[groups]]\nid = "payments"\nlabel = "決済"\nreason = "請求額を確定する"\nmembers = [{path = "src/payments"}]\n\n# --responsibilities responsibilities.toml',
      ],
      note: "人が確認した責務、AI の提案、名前と処理の一致を区別しています。複数の責務にまたがるファイルの集計には、人が確認したものだけを使います。",
    },
  };
  return { views, actionsFor, timeline };
}
