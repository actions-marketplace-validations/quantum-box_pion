// Appended only to the temporary copy of the real CLI output used in CI.
// Interact with controls, without calling private rendering functions.
(() => {
  function require(value: unknown, message: string): asserts value {
    if (!value) throw new Error(message);
  }
  function visible(selector: string): HTMLElement;
  function visible<T extends HTMLElement>(selector: string, type: { new (): T }): T;
  function visible(selector: string, type = HTMLElement) {
    const el = document.querySelector(selector);
    require(el instanceof type && el.getClientRects().length && !el.matches(":disabled"), "Missing control " +
      selector);
    for (let node: HTMLElement | null = el; node; node = node.parentElement) {
      const style = getComputedStyle(node);
      require(style.visibility === "visible" && Number(style.opacity) > 0, "Invisible control " + selector);
    }
    return el;
  }
  try {
    visible("#browse-graph[aria-pressed=true]");
    visible("canvas");
    require(!document.querySelector("#crate-filters, #scene-controls"), "Unexpected controls over the map");
    const settings = document.querySelector<HTMLDetailsElement>("#explorer-panel #graph-settings");
    require(settings && !settings.open && !settings.querySelector("select")?.getClientRects().length,
      "Graph settings must start collapsed in the explorer");
    require(settings.querySelector<HTMLSelectElement>("#structure-view")?.value === "changes",
      "Review did not open on the change");
    const problems = visible("#toggle-problems");
    require(problems.getAttribute("aria-expanded") === "false", "Problems covered the map on startup");
    problems.click();
    require(visible("#wb-problems").childElementCount, "Missing problems");
    require(visible("#problem-stats").innerText.includes("ファイルを判定"), "Missing thresholds");
    const finding = document.querySelector<HTMLButtonElement>("#wb-problems .wb-problem:not(:disabled)");
    if (finding) {
      finding.click();
      require(visible("#source-path").innerText === finding.dataset.path, "Problem opened the wrong source");
      visible("#browse-graph").click();
    }
    visible("#close-problems").click();
    require(!document.querySelector("#problems-panel")?.getClientRects().length, "Problems stayed open");
    visible("#browse-insights").click();
    visible("#insights:modal");
    const modal = visible("#insights[open]").getBoundingClientRect();
    require(modal.width > 0 &&
      modal.height > 0 &&
      modal.right > 0 &&
      modal.bottom > 0 &&
      modal.left < innerWidth &&
      modal.top < innerHeight, "Review is offscreen");
    visible("#insights[open] [data-view=functions]").click();
    const field = visible("#insights-query", HTMLInputElement);
    field.value = "is_expired";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    const detail = visible("#insights-detail");
    require(detail.textContent.includes("token_roundtrip"), "Missing path to token_roundtrip");
    visible("#insights-detail .runtime-route summary").click();
    const steps = visible("#insights-detail .runtime-route[open] ol");
    require(steps.innerText.includes("token_roundtrip") &&
      steps.innerText.includes("is_expired") &&
      steps.innerText.includes("参照・実測ともにあり"), "Missing evidence for observed calls");
    const link = visible("#insights-detail button.review-link");
    const line = Number(link.textContent.split(":").pop());
    require(link.textContent.includes("core/src/token.rs:") && line > 0, "Wrong definition");
    link.click();
    require(visible("#source-line-" + line + ".active").textContent.includes("is_expired"), "Wrong source line");
    visible("#back-to-insights").click();
    require(visible("#insights[open] #insights-query", HTMLInputElement).value === "is_expired", "Lost selection");
    const tab = (name: ViewName) => {
      const control = visible("#insights [data-view=" + name + "]");
      control.click();
      require(control.getAttribute("aria-pressed") === "true" &&
        detail.innerText.trim(), "No visible details for " + name);
    };
    const clickButton = (name: string) => {
      const button = [...detail.querySelectorAll("button")].find((b) => b.innerText.trim() === name);
      require(button && button.getClientRects().length && !button.disabled, "Missing " + name);
      button.click();
    };
    const contains = (value: string) => require(detail.innerText.includes(value), "Missing " + value);
    clickButton("唯一のテストを外すと？");
    contains("今回の実測でこの1件");
    const toggle = visible("#insights-detail input[type=checkbox]", HTMLInputElement);
    toggle.click();
    require(toggle.checked, "Cannot simulate removing a test");
    contains("失います");
    contains("今回の実測に対応するテストがなくなります");
    clickButton("← 前の項目");
    contains("is_expired");
    tab("candidates");
    contains("is_expired");
    clickButton("変異を確認");
    contains("変更後も通過");
    contains("self.age > LIMIT");
    clickButton("fx-core::token::Token::is_expired()");
    clickButton("仕様を確認");
    contains("expiry-boundary");
    contains("判定不能");
    contains("<" + "/script>");
    tab("inputs");
    contains("core/src/review.html");
    const search = (term: string) => {
      field.value = term;
      field.dispatchEvent(new Event("input", { bubbles: true }));
    };
    tab("modules");
    search("core/src/token.rs");
    contains("凝集度");
    contains("参照構造の平均類似度");
    contains("Rust の検証範囲");
    contains("is_expired");
    visible("#insights-detail .design-clusters span");
    clickButton("結合の根拠");
    contains("core/src/token.rs");
    tab("similarity");
    search("from_str");
    contains("参照構造");
    contains("共通の参照先");
    contains("default()");
    const selected = visible("#insights-detail .near-choice[aria-pressed=true]");
    require(selected.innerText.includes("距離 0."), "No structural distance");
    require(selected.nextElementSibling ===
      visible("#insights-detail .near-comparison"), "Comparison evidence must follow the chosen neighbor");
    contains("共通 1 件");
    clickButton("共通点が 2 件以上");
    contains("共通点が 2 件以上の候補はありません");
    clickButton("共通点が 2 件以上");
    contains("共通の参照先");
    visible("#insights-detail [data-axis=meaning]").click();
    contains("埋め込みは未指定");
    clickButton("テスト経路");
    contains("from_str");
    clickButton("← 前の項目");
    contains("埋め込みは未指定");
    visible("#insights-detail [data-axis=structure]").click();
    clickButton("この関数を基準にする");
    require(visible("#insights-detail h3").innerText.includes("default()"), "Wrong comparison target");
    clickButton("← 前の項目");
    contains("共通の参照先");
    search("is_expired");
    contains("この軸で表示できる候補はありません");
    tab("connections");
    search("core/src/token.rs");
    contains("直接参照");
    tab("resources");
    search("is_expired");
    contains("age");
    contains("読み取り側");
    contains("self.age > LIMIT");
    tab("groups");
    search("期限判定");
    contains("人の判断");
    contains("is_expired");
    clickButton("却下を記録");
    contains("却下を記録しました");
    clickButton("確認して記録");
    contains("確認を記録しました");
    visible("#insights-detail .design-decision [role=status]");
    const preview = "#insights-detail .design-decision";
    visible(preview + " summary").click();
    const toml = () => visible(preview + " pre").textContent;
    require(toml().includes('id = "expiry"') &&
      toml().includes('{ path = "core/src/token.rs" }') &&
      !toml().includes("reject = true"), "The export changed the path selector");
    clickButton("判断を取り消す");
    require(!toml().includes("expiry"), "Decision survived removal");
    clickButton("確認して記録");
    tab("files");
    tab("groups");
    search("期限判定");
    require(visible(preview + " input[type=checkbox]", HTMLInputElement).checked, "Lost a path-based decision");
    tab("timeline");
    contains("before");
    contains("設計品質の推移");
    visible("#insights-detail .design-trend meter");
    const diagram = () =>
      [...visible("#insights-detail .period-drawing").children].find((node) => node.getClientRects().length);
    require(diagram(), "No visible historical graph");
    const period = visible("#insights-detail .period-graph select", HTMLSelectElement);
    period.value = "core/src/token.rs";
    period.dispatchEvent(new Event("change", { bubbles: true }));
    require(diagram()
      ?.getAttribute("aria-label")
      ?.includes("core/src/token.rs"), "Historical graph did not recenter");
    tab("rules");
    contains("token-to-root");
    tab("trace");
    field.value = "is_expired";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    contains("token_roundtrip");
    tab("cycles");
    tab("pairs");
    tab("files");
    require(visible("#insights-list").textContent.includes("core/src/token.rs"), "Missing file list");
    visible("#insights form button").click();
    visible("#source-line-" + line + " button[data-review-function]").click();
    visible("#insights[open]");
    contains("is_expired");
    contains("token_roundtrip");
    visible("#insights form button").click();
    require(!document.querySelector("#insights[open]"), "Failed to close");
    // Exercise both local graph modes and the path back to the workspace.
    visible("#source-file-dependencies").click();
    visible("#graph-source").click();
    require(visible("#source-file", HTMLSelectElement).value === "src/token.rs", "Wrong graph source");
    visible("#source-line-1.active");
    visible("#open-code-graph").click();
    visible("#code-back").click();
    const explorer = visible("#toggle-explorer");
    const explorerClosed = () => explorer.getAttribute("aria-expanded") === "false";
    if (explorerClosed()) explorer.click();
    visible("#graph-settings summary").click();
    const structure = visible("#structure-view", HTMLSelectElement);
    structure.value = "changes";
    structure.dispatchEvent(new Event("change", { bubbles: true }));
    if (explorerClosed()) explorer.click();
    require(!document.querySelector<HTMLDetailsElement>("#scene-notes")?.open, "Notes should start closed");
    visible("#scene-notes summary").click();
    require(visible("#change-summary").innerText.includes("銀河はクレート"), "Missing galaxy overview");
    require(!visible("#structure-view").closest(".reviewing")?.querySelector(".general:not([hidden])")?.checkVisibility(),
      "Review shows unrelated filters");
    const changedFile = visible("#change-file", HTMLSelectElement);
    require(changedFile.options.length > 1, "Missing changed file");
    const canvas = visible("canvas", HTMLCanvasElement);
    const drawing = canvas.getContext("2d");
    require(drawing &&
      drawing.getImageData(0, 0, canvas.width, canvas.height).data.some((v) => v !== 0), "Empty dependency map");
    const resetView = visible("#reset-view");
    const pixels = () => drawing.getImageData(0, 0, canvas.width, canvas.height).data;
    resetView.click();
    const home = pixels();
    canvas.dispatchEvent(new WheelEvent("wheel", { deltaX: 140, deltaY: 90, cancelable: true }));
    const rotated = pixels();
    const difference = (image: Uint8ClampedArray) => {
      let changed = 0;
      for (let i = 0; i < image.length; i += 4) if (Math.abs(home[i] - image[i]) > 32) changed++;
      return changed;
    };
    require(difference(rotated) > 100, "Galaxy view did not rotate");
    resetView.click();
    require(difference(pixels()) < 100, "Reset moved the galaxies away from their original positions");
    const galaxy = visible("#change-crate", HTMLSelectElement);
    const changedCore = [...galaxy.options].find((option) => option.text.startsWith("fx-core（変更 "));
    require(changedCore, "Missing changed crate");
    galaxy.value = changedCore.value;
    galaxy.dispatchEvent(new Event("change", { bubbles: true }));
    visible("#change-back");
    require(visible("#change-summary").innerText.includes("星座"), "Crate did not open its constellations");
    require(visible("#graph-path").innerText.includes("fx-core"), "Missing crate in the graph toolbar");
    visible("#browse-source").click();
    if (explorerClosed()) explorer.click();
    const token = [...changedFile.options].find((option) => option.text.includes("src/token.rs"));
    require(token, "Missing change to token.rs");
    changedFile.value = token.value;
    changedFile.dispatchEvent(new Event("change", { bubbles: true }));
    visible("canvas");
    require(visible("#graph-path").innerText.includes("src/token.rs"), "Filter did not reveal the changed file");
    visible("#change-back").click();
    require(galaxy.value === changedCore.value && changedFile.value === "", "Lost the selected crate on return");
    if (explorerClosed()) explorer.click();
    galaxy.value = "";
    galaxy.dispatchEvent(new Event("change", { bubbles: true }));
    require(visible("#change-summary").innerText.includes("銀河"), "Lost the galaxy overview");
    visible("#browse-test-plan").click();
    const planned = visible("#test-plan-crate", HTMLSelectElement);
    require(visible("#test-plan-totals").innerText.includes("ファイル単位の結合テスト 1 本"),
      "Missing integration test count");
    const tools = [...planned.options].find((option) => option.text.startsWith("fx-tools "));
    require(tools, "Missing integration test target");
    planned.value = tools.value;
    planned.dispatchEvent(new Event("change", { bubbles: true }));
    require(visible("#test-plan-crate-detail code").innerText === "test", "Wrong integration executable");
    const evidence = visible("#test-plan-evidence summary");
    evidence.click();
    require(visible("#test-plan-evidence-list").innerText.includes("tools/README.md"),
      "Missing documentation exclusion");
    evidence.click();
    const core = [...planned.options].find((option) => option.text.startsWith("fx-core "));
    require(core, "Missing fx-core test selection");
    planned.value = core.value;
    planned.dispatchEvent(new Event("change", { bubbles: true }));
    const route = visible("#test-plan-crate-detail summary");
    require(route.innerText.includes("token_roundtrip"), "Missing selected test");
    route.click();
    require(visible("#test-plan-crate-detail details[open] ol").innerText.includes(
      "is_expired"
    ), "Missing reference path from the edited function");
    visible("#test-plan-scenarios summary").click();
    require(visible("#test-plan-scenarios-list").innerText.includes("sign_in.yaml"), "Missing selected scenario");
    visible("#test-plan-crate-detail button").click();
    const collapsed = explorerClosed();
    if (collapsed) explorer.click();
    require(visible("#crate", HTMLSelectElement).selectedOptions[0].text === "fx-core", "Wrong crate on the map");
    require(structure.value === "all" && structure.selectedOptions[0].text === "構造と参照",
      "Expected the workspace structure and references");
    if (collapsed) explorer.click();
    visible("#legend");
    visible("#map-help");
    const zoom = () => visible("#zoom-level").textContent;
    visible("#reset-view").click();
    require(zoom() === "110%", "Wrong initial graph scale");
    visible("#zoom-in").click();
    require(zoom() === "132%", "Zoom did not update");
    visible("#reset-view").click();
    require(zoom() === "110%", "View did not reset");
    const viewport = visible("#graph-viewport");
    require(viewport.scrollWidth <= viewport.clientWidth + 1, "Graph controls overflow the editor");
    if (!explorerClosed()) explorer.click();
    require(!document.querySelector("#explorer-panel")?.getClientRects().length, "Explorer stayed open");
    visible("#focus-search").click();
    const searchField = visible("#search", HTMLInputElement);
    require(document.activeElement === searchField, "Search did not receive focus");
    searchField.value = "fx-core";
    searchField.dispatchEvent(new Event("input", { bubbles: true }));
    require(visible("#explorer").querySelectorAll(".crate-row").length === 1, "Explorer ignored filter");
    const submit = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    searchField.dispatchEvent(submit);
    require(submit.defaultPrevented, "Search Enter was not handled");
    if (explorerClosed()) {
      require(document.activeElement === visible("#browse-graph"), "Compact search lost graph focus");
      explorer.click();
    } else {
      require(document.activeElement === visible('#explorer .crate-row[aria-expanded="true"]'),
        "Search should focus the matching crate without toggling it");
    }
    visible('#explorer button[title="src/token.rs"]').click();
    require(visible("#source-file", HTMLSelectElement).value === "src/token.rs", "Explorer opened wrong file");
    visible("#source-lines .wb-kw");
    const metrics = visible("#source-metrics");
    require(metrics.innerText.includes("凝集度 対象外"), "Single production function treated as zero cohesion");
    metrics.click();
    visible("#insights[open] [data-view=modules][aria-pressed=true]");
    contains("core/src/token.rs");
    visible("#insights form button").click();
    const sourceFile = visible("#source-file", HTMLSelectElement);
    sourceFile.value = "src/config.rs";
    sourceFile.dispatchEvent(new Event("change"));
    require(visible("#source-metrics").innerText.includes("凝集度 16%"), "File changed without updating cohesion");
    visible("#source-metrics").click();
    contains("core/src/config.rs");
    visible("#insights form button").click();
    require(!canvas.getClientRects().length, "Graph overlaps source");
    visible("#browse-graph").click();
    visible("canvas");
    visible("#browse-details").click();
    require(visible("#details h2").innerText === "fx-core", "Details lost the selected crate");
    visible("#close-panel").click();
    require(!document.querySelector("#inspector")?.getClientRects().length, "Inspector stayed open");
    document.documentElement.dataset.pionReview = "passed";
    document.title = "PASS · Pion Space";
  } catch (error) {
    document.title = "FAIL · " + (error instanceof Error ? error.message : String(error));
    document.documentElement.dataset.pionReview = "failed";
    throw error;
  }
})();
