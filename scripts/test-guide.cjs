// Run with Node and Playwright (Chromium installed): node scripts/test-guide.cjs
const assert = require("node:assert/strict");
const { test } = require("node:test");
const { pathToFileURL } = require("node:url");
const { chromium } = require("playwright");
const url = pathToFileURL("docs/guide/index.html").href;

async function visit(t, options = {}) {
  const browser = await chromium.launch({ executablePath: process.env.CHROME });
  t.after(() => browser.close());
  const page = await browser.newPage({ offline: true, ...options });
  page.setDefaultTimeout(2000);
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  page.on("request", r => { if (!r.url().startsWith("file:")) errors.push(r.url()); });
  t.after(() => assert.deepEqual(errors, []));
  await page.goto(url);
  return page;
}

// obligation: enum-comparable.GuideLesson
// obligation: entity-fields.GuideVisit
// obligation: rule-success.GuideOpensOnTheBoard
// obligation: rule-entity-creation.GuideOpensOnTheBoard.1
// obligation: rule-success.ChooseGuideLesson
// obligation: rule-success.CompleteGuideLesson
// obligation: rule-failure.CompleteGuideLesson.2
// obligation: surface-exposure.OnboardingGuidePage
test("keyboard lessons follow the bug, then explore both groupings", async t => {
  const p = await visit(t);
  const count = () => p.locator("[data-lesson].done").count();
  assert.equal(await p.locator("[data-lesson]").count(), 5);
  await p.keyboard.press("j");
  assert.match(await p.innerText(".sel"), /Order emails/);
  assert.equal(await count(), 1);
  const current = () => p.locator('[aria-current="step"]').getAttribute("data-lesson");
  assert.equal(await current(), "dispatch");
  assert.match(await p.innerText("#result"), /Backlog/i);
  await p.keyboard.press("Space");
  assert.match(await p.innerText(".t-heads .cur"), /RUNNING/);
  assert.equal(await count(), 2);
  assert.equal(await current(), "agent");
  assert.match(await p.innerText("#result"), /Running/i);
  await p.keyboard.press("Space");
  assert.equal(await count(), 2);
  assert.ok(await p.isVisible("#t-agent"));
  await p.click("#tab-2");
  await p.click("#btn-back");
  assert.ok(await p.isVisible("#t-agent"));
  await p.keyboard.press("Control+b");
  await p.keyboard.press("Space");
  assert.equal(await count(), 3);
  assert.equal(await current(), "epic");
  assert.match(await p.innerText("#result"), /agent/i);
  await p.keyboard.press("Space");
  assert.equal(await count(), 4);
  assert.equal(await current(), "package");
  assert.match(await p.innerText("#result"), /Refunds/);
  await p.keyboard.press("Space");
  assert.equal(await count(), 5);
  assert.ok(await p.isVisible("#graph"));
  assert.match(await p.innerText("#mini-title"), /Release 2.4/);
  assert.match(await p.innerText("#graph-result"), /Refunds/);
  assert.ok(await p.isVisible('#step-2 a[href$="#your-first-task"]'));
});

// obligation: rule-failure.ChooseGuideLesson.1
// obligation: rule-failure.RestartGuide.1
// obligation: rule-failure.ExploreFreely.1
// obligation: rule-success.RestartGuide
// obligation: rule-success.ExploreFreely
// obligation: rule-failure.CompleteGuideLesson.1
// obligation: surface-provides.OnboardingGuidePage
test("skip, stray, retry, explore, revisit and restart", async t => {
  const p = await visit(t);
  const count = () => p.locator("[data-lesson].done").count();
  await p.click("#advance");
  await p.keyboard.press("j");
  await p.keyboard.press("Space");
  assert.equal(await count(), 0);
  await p.click("#retry");
  assert.match(await p.innerText(".sel"), /Order emails/);
  await p.click("#free");
  await p.keyboard.press("Space");
  assert.equal(await count(), 0);
  await p.click('[data-lesson="dispatch"]');
  await p.keyboard.press("Space");
  assert.equal(await count(), 1);
  await p.click("#tab-2");
  for (const id of ["#free", "#restart", "#advance"]) assert.ok(!await p.isVisible(id));
  await p.click("#tab-1");
  await p.click("#restart");
  assert.equal(await count(), 0);
  await p.keyboard.press("ArrowDown");
  assert.equal(await count(), 1);
  await p.reload();
  assert.equal(await count(), 0);
});

test("touch can finish every lesson without a keyboard", async t => {
  const p = await visit(t, { hasTouch: true, viewport: { width: 375, height: 760 } });
  for (let n = 1; n <= 5; n++) {
    await p.tap("#try-key");
    if (n === 3) await p.tap("#try-key");
    assert.equal(await p.locator("[data-lesson].done").count(), n);
    assert.ok(await p.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  }
  assert.ok(await p.isVisible("#graph"));
});

// A mouse user can play all six actions from the same spot at laptop size.
test("laptop tour needs six clicks and zero lesson-text scroll", async t => {
  const p = await visit(t, { viewport: { width: 1366, height: 768 } });
  const button = await p.locator("#try-key").boundingBox();
  const x = button.x + button.width / 2, y = button.y + button.height / 2;
  for (let action = 0; action < 6; action++) {
    assert.ok(await p.evaluate(({ x, y }) =>
      document.elementFromPoint(x, y)?.closest("#try-key") &&
      window.scrollY === 0 &&
      [...document.querySelectorAll("aside p, aside h2, aside button")].every(el => {
        const rect = el.getBoundingClientRect();
        return rect.top >= 0 && rect.bottom <= innerHeight;
      }), { x, y }));
    await p.mouse.click(x, y);
  }
  assert.equal(await p.locator("[data-lesson].done").count(), 5);
  assert.ok(await p.isVisible("#graph"));
  assert.equal(await p.locator(":focus").getAttribute("id"), "btn-back");
});

test("the walkthrough works offline with scripting disabled", async t => {
  const p = await visit(t, { javaScriptEnabled: false });
  assert.match(await p.innerText("#tour-text"), /Order emails.*retry/);
  assert.ok(!await p.isVisible("#term"));
});

test("package deep link and free play preserve the open board", async t => {
  const p = await visit(t, { colorScheme: "dark" });
  await p.goto(url + "#whole-picture/62");
  await p.reload();
  assert.match(await p.innerText("#mini-title"), /On-call week/);
  await p.click("#btn-back");
  await p.click("#free");
  await p.click('#t-status [data-key="l"]');
  assert.match(await p.innerText(".t-heads .cur"), /RUNNING/);
  await p.keyboard.press("?");
  await p.click("#btn-next");
  await p.click("#btn-back");
  assert.ok(await p.isVisible("#t-help"));
  await p.keyboard.press("Escape");
  assert.ok(!await p.isVisible("#t-help"));
});
