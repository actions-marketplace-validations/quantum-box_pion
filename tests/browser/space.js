// Appended only to the temporary copy of the real CLI output used in CI.
// Interact with controls, without calling private rendering functions.
(() => {
  const require = (value, message) => { if (!value) throw new Error(message); };
  const visible = selector => {
    const el = document.querySelector(selector);
    require(el && el.getClientRects().length && !el.disabled, "Missing control " + selector);
    for (let node = el; node; node = node.parentElement) {
      const style = getComputedStyle(node);
      require(style.visibility === "visible" && Number(style.opacity) > 0,
        "Invisible control " + selector);
    }
    return el;
  };
  try {
    visible("#browse-insights").click();
    const modal = visible("#insights[open]").getBoundingClientRect();
    require(modal.width > 0 && modal.height > 0 && modal.right > 0 && modal.bottom > 0 &&
      modal.left < innerWidth && modal.top < innerHeight, "Review is offscreen");
    visible("#insights[open] [data-view=functions]").click();
    const field = visible("#insights-query");
    field.value = "is_expired";
    field.dispatchEvent(new Event("input", {bubbles:true}));
    const detail = visible("#insights-detail");
    require(detail.textContent.includes("token_roundtrip"), "Missing path to token_roundtrip");
    visible("#insights-detail .runtime-route summary").click();
    const steps = visible("#insights-detail .runtime-route[open] ol");
    require(steps.innerText.includes("token_roundtrip") && steps.innerText.includes("is_expired")
      && steps.innerText.includes("参照・実測ともにあり"), "Missing evidence for observed calls");
    const link = visible("#insights-detail button.review-link");
    const line = Number(link.textContent.split(":").pop());
    require(link.textContent.includes("core/src/token.rs:") && line > 0, "Wrong definition");
    link.click();
    require(visible("#source-line-"+line+".active").textContent.includes("is_expired"), "Wrong source line");
    visible("#back-to-insights").click();
    require(visible("#insights[open] #insights-query").value === "is_expired", "Lost selection");
    const tab = name => {
      const control = visible("#insights [data-view="+name+"]");
      control.click();
      require(control.getAttribute("aria-pressed") === "true" && detail.innerText.trim(),
        "No visible details for " + name);
    };
    const clickButton = (name) => {
      const button = [...detail.querySelectorAll("button")].find(b => b.innerText.trim() === name);
      require(button && button.getClientRects().length && !button.disabled, "Missing " + name);
      button.click();
    };
    const contains = value => require(detail.innerText.includes(value), "Missing " + value);
    clickButton("唯一のテストを外すと？");
    contains("今回の実測でこの1件");
    const toggle = visible("#insights-detail input[type=checkbox]");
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
    tab("timeline");
    contains("before");
    const diagram = () => [...visible("#insights-detail .period-drawing").children]
      .find(node => node.getClientRects().length);
    require(diagram(), "No visible historical graph");
    const period = visible("#insights-detail .period-graph select");
    period.value = "core/src/token.rs";
    period.dispatchEvent(new Event("change",{bubbles:true}));
    require(diagram().getAttribute("aria-label").includes("core/src/token.rs"),
      "Historical graph did not recenter");
    tab("rules");
    contains("token-to-root");
    tab("trace");
    field.value = "is_expired";
    field.dispatchEvent(new Event("input", {bubbles:true}));
    contains("token_roundtrip");
    tab("cycles");
    tab("pairs");
    tab("files");
    require(visible("#insights-list").textContent.includes("core/src/token.rs"), "Missing file list");
    visible("#insights form button").click();
    visible("#source-line-"+line+" button[data-review-function]").click();
    visible("#insights[open]");
    contains("is_expired");
    contains("token_roundtrip");
    visible("#insights form button").click();
    require(!document.querySelector("#insights[open]"), "Failed to close");
    document.documentElement.dataset.pionReview = "passed";
    document.title = "PASS · Pion Space";
  } catch (error) {
    document.title = "FAIL · " + error.message;
    document.documentElement.dataset.pionReview = "failed";
    throw error;
  }
})();
