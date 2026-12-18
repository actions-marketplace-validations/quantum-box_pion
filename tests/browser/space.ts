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
    // The quality view opens first, laid out as an editor window; the map
    // and the review are editor tabs beside the files.
    require(document.querySelector("#wb-tree .wb-dir[aria-expanded=true]"), "Folders of the open file not expanded");
    const file = visible("#wb-tree .wb-file");
    file.click();
    const path = file.dataset.path!;
    require(visible("#wb-crumbs").dataset.path === path, "Wrong file in the editor");
    const opened = visible("#tabs [data-mode=file][aria-selected=true]");
    require(opened.dataset.path === path && opened.classList.contains("tab-preview"), "File not opened in a preview tab");
    require(visible("#wb-summary").innerText.includes("分岐の合計"), "Missing file figures");
    require(visible("#wb-code").innerText.includes("分岐 "), "Missing function figures");
    require(document.querySelector("#wb-code .wb-kw"), "Missing syntax highlighting");
    require(visible("#wb-status").innerText.includes("ファイルを判定"), "Missing thresholds");
    visible("#toggle-explorer").click();
    require(!document.querySelector("#wb-tree")!.getClientRects().length, "Explorer did not hide");
    visible("#toggle-explorer").click();
    visible("#tabs [data-mode=structure]").click();
    require(document.querySelector(".wb-editor[hidden]"), "File still covers the map");
    require(document.querySelector("#tabs [data-mode=structure][aria-selected=true]"), "Map tab not selected");
    require(visible("#wb-problems").childElementCount, "Problems left with the file");
    visible("#tabs [data-mode=review]").click();
    require(document.querySelector("#tabs [data-mode=review][aria-selected=true]") &&
      !document.querySelector("#insights:modal"), "Review is not a tab");
    opened.click();
    require(document.querySelector("#tabs [data-mode=file][aria-selected=true]") === opened &&
      !document.querySelector("#insights[open]"), "File tab did not come back");
    visible("#tabs [data-mode=file][aria-selected=true] .tab-close").click();
    require(!document.querySelector("#tabs [data-mode=file]") &&
      document.querySelector("#tabs [aria-selected=true]"), "Closing the tab left nothing selected");
    visible("#tabs [data-mode=structure]").click();
    require(!document.querySelector("#insights[open]"), "Review still open on the map tab");
    visible("#browse-insights").click();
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
    visible("#source-tools summary").click();
    visible("#source-file-dependencies").click();
    visible("#graph-source").click();
    require(visible("#source-file", HTMLSelectElement).value === "src/token.rs", "Wrong graph source");
    visible("#source-line-1.active");
    visible("#open-code-graph").click();
    visible("#code-back").click();
    const structure = visible("#structure-view", HTMLSelectElement);
    structure.value = "changes";
    structure.dispatchEvent(new Event("change", { bubbles: true }));
    require(!document.querySelector<HTMLDetailsElement>("#scene-notes")?.open, "Notes should start closed");
    visible("#scene-notes summary").click();
    require(visible("#change-summary").innerText.includes("変更"), "Missing change summary");
    require(!visible("#structure-view").closest(".reviewing")?.querySelector(".general:not([hidden])")?.checkVisibility(),
      "Review shows unrelated filters");
    require(visible("#change-file", HTMLSelectElement).options.length > 1, "Missing changed file");
    const canvas = visible("canvas", HTMLCanvasElement);
    const drawing = canvas.getContext("2d");
    require(drawing &&
      drawing.getImageData(0, 0, canvas.width, canvas.height).data.some((v) => v !== 0), "Empty dependency map");
    visible("#browse-test-plan").click();
    const planned = visible("#test-plan-crate", HTMLSelectElement);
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
    require(visible("#crate", HTMLSelectElement).selectedOptions[0].text === "fx-core", "Wrong crate on the map");
    document.documentElement.dataset.pionReview = "passed";
    document.title = "PASS · Pion Space";
  } catch (error) {
    document.title = "FAIL · " + (error instanceof Error ? error.message : String(error));
    document.documentElement.dataset.pionReview = "failed";
    throw error;
  }
})();
