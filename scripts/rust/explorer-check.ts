// SPDX-License-Identifier: Apache-2.0
/**
 * Drives the evidence explorer (`evidence/state.html`) and asserts that what it shows is true of
 * its own data: the rows a filter or a matrix cell lists, which figures are compared and ranked,
 * each blank's reason, each row's side (ours or rival), and the calls behind grouped figures.
 *
 *     bun scripts/rust/explorer-check.ts             the real report's data, current code, written to `evidence/state.html`
 *     bun scripts/rust/explorer-check.ts --fixture   the committed fixture
 *
 * Why these and only these: a wrong figure, a false "best", a copy marked as a rival or a blank
 * with the wrong reason looks fine on screen, so the reader trusts it, and no screenshot shows it.
 * How controls behave (a menu opening, a key, a modifier click, state kept across tabs) is left
 * out: a broken control shows itself at its first use, and a check of it breaks on every interface
 * change while catching nothing a reader would believe wrongly. Exits non-zero on any failed check
 * or page error.
 */
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { readBaseline } from "../../bench/prior-art/publication";
import { openBrowser } from "../browser";
import { scratchDir } from "../scratch";
import { fixtureData } from "./explorer-fixture";
import { renderPage, reportData, writePage } from "./inspection";
import { inputNames, RETURNS, timedWords } from "./throughput-rows";

// `--fixture` drives the page built from the committed fixture (`explorer-fixture.ts`), so the
// check runs on any checkout and in the commit hook; without it, the real report's data. Either
// way the page is rendered here with the CURRENT code (`reportData`): checking `evidence/state.html`
// as stored judged whatever code last wrote it, so a fixed defect still failed and a new one passed.
// Without `--fixture` the run rewrites `evidence/state.html` itself (below).
const fixture = process.argv.includes("--fixture");
const data = fixture ? fixtureData() : await reportData();
// The most common comparability values, in the words the page shows, from their one owner.
const VALID = inputNames().ofJob("clean").label;
const PLAIN = new URLSearchParams({
  timed: timedWords({ copy: "none", reuse: "nothing" }),
  delivery: RETURNS.Tree,
  form: "&[u8]",
  representation: "Materialized tree",
}).toString();
// The kind of result two of our calls share, so our Library folds them on one input.
const SOURCE_NUMBERS = PLAIN.replace("Materialized+tree", "Source+numbers");
// The real capture is checked in the page the maintainer opens (`writePage`: `evidence/state.html`),
// so the page that passed is the page read: a check of a scratch copy passed a sort fix while the
// opened page kept the code that last wrote it, and the fix looked absent. The fixture never
// overwrites that page. Disposed at the end of this module, after the `finally` closed the browser.
using scratch = scratchDir("pjr-explorer-");
let page = join(scratch.path, "state.html");
if (fixture) writeFileSync(page, await renderPage(data));
else page = await writePage(data);
const view = await openBrowser("chrome");
let failed = false;
const check = (name: string, ok: boolean, detail: unknown) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : " · " + JSON.stringify(detail)}`);
  if (!ok) failed = true;
};
// Runs in the page's own world, where its functions and the error collector live. Page scripts are
// template strings: a backtick or `${` inside one, a comment's included, ends or splices the string.
const run = async <T>(expression: string): Promise<T> => {
  const { result, exceptionDetails } = (await view.cdp("Runtime.evaluate", {
    expression,
    returnByValue: true,
    awaitPromise: true,
  })) as { result: { value: T }; exceptionDetails?: { exception?: { description?: string } } };
  if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? "evaluate");
  return result.value;
};
const params = () => run<string>("location.hash.slice(1)");
// A render can fill in over several frames: read the page only once it settles (`aria-busy`), or
// the next query meets a half-built view. A page error ends the wait, so a crash cannot hang it.
const settled = `
  await new Promise(requestAnimationFrame);
  while (document.querySelector('[aria-busy="true"]') && !globalThis.__errors.length)
    await new Promise(requestAnimationFrame);`;
const open = (hash: string) =>
  run(
    `(async () => {
      history.pushState(null, "", "#" + ${JSON.stringify(hash)});
      dispatchEvent(new PopStateEvent("popstate"));${settled}
    })()`,
  );
// A real click on the element's centre, as a mouse makes it (move, press, release): the page's
// handlers and CSS `:hover` follow only real input, never a dispatched DOM event.
async function click(selector: string) {
  const box = await run<{ x: number; y: number } | { covered: string } | null>(`(() => {
    const node = document.querySelector(${JSON.stringify(selector)});
    if (!node) return null;
    node.scrollIntoView({ block: "center" });
    const r = node.getBoundingClientRect();
    const x = r.left + r.width / 2, y = r.top + r.height / 2;
    // A real click lands on whatever is on top at that point: a sticky column or header over the
    // target took the click silently, and the check then judged a click that never happened.
    const top = document.elementFromPoint(x, y);
    if (top !== node && !node.contains(top))
      return {
        covered:
          (top?.tagName ?? "nothing") + "." + (top?.className ?? "") + " " + (top?.textContent ?? "").slice(0, 40) +
          " at " + JSON.stringify(top?.getBoundingClientRect()) + ", target at " + JSON.stringify(r),
      };
    return { x, y };
  })()`);
  if (!box) throw new Error("nothing matches " + selector);
  if ("covered" in box)
    throw new Error(selector + " is covered by " + box.covered + ": the click would land there");
  const at = { x: box.x, y: box.y };
  await view.cdp("Input.dispatchMouseEvent", { type: "mouseMoved", ...at });
  const press = { ...at, button: "left", clickCount: 1 } as const;
  await view.cdp("Input.dispatchMouseEvent", { type: "mousePressed", ...press });
  await view.cdp("Input.dispatchMouseEvent", { type: "mouseReleased", ...press });
  await run(`(async () => {${settled}
  })()`);
}

try {
  await view.cdp("Page.enable");
  await view.cdp("Page.addScriptToEvaluateOnNewDocument", {
    source: `globalThis.__errors = [];
      addEventListener("error", (e) => __errors.push(String(e.error?.stack ?? e.message)));`,
  });
  await view.cdp("Emulation.setDeviceMetricsOverride", {
    width: 1400,
    height: 1000,
    deviceScaleFactor: 1,
    mobile: false,
  });
  await view.navigate("file://" + page);
  // A page that threw while loading (a tab spec the page refuses, a data field it cannot read)
  // leaves every later step failing on a symptom; stop with the page's own message, which names
  // the fix.
  const loadErrors = await run<string[]>("globalThis.__errors");
  if (loadErrors.length > 0)
    throw new Error("the page threw while loading:\n" + loadErrors.join("\n"));
  /* oxlint-disable eslint/no-await-in-loop */

  // The working set must use the window at EVERY size: while rows continue, the scroll box is most
  // of the window tall and its grid fills the box, from a phone to a wide desktop, short to tall.
  // No size is the target; a layout tuned to one breaks at its neighbours. A height cap meant for
  // the details pane (which the matrix and the hidden-pane view lack) once left a third of a
  // laptop window used, and a content-wide grid left a blank strip; both passed every DOM check.
  // The box's own height is measured, not its bottom edge: on a short page a capped box still sits
  // near the window bottom. The rest of this file runs at its own size.
  const resize = (width: number, height: number) =>
    view.cdp("Emulation.setDeviceMetricsOverride", {
      width,
      height,
      deviceScaleFactor: 1,
      mobile: false,
    });
  const cramped: unknown[] = [];
  // Every tab's default view (what a reader opens first), plus the Throughput matrix and its
  // hidden-pane view: a sweep over two views once passed while the default views went unchecked.
  const tabNames = await run<string[]>(
    `[...document.querySelectorAll("nav button")].map((b) => b.textContent)`,
  );
  const layouts = [
    ...tabNames.map((name) => "tab=" + encodeURIComponent(name)),
    "tab=Throughput&view=matrix&down=library&across=input",
    "tab=Throughput&wide=1",
  ];
  // A continuous walk, never a list of sizes: a layout is judged by how it adapts as the space
  // changes, and a list of chosen sizes (one per CSS region, a reported window) passed layouts that
  // broke between them and had to grow with every new breakpoint. The width walks narrow to wide
  // in steps smaller than any column or control, so nothing appears or breaks unseen between two;
  // the height cycles short to tall along the walk, so every height meets narrow and wide windows.
  const WALK = { from: 320, to: 2560, step: 40, heights: [600, 760, 900, 1100, 1440] };
  const sizes = Array.from(
    { length: (WALK.to - WALK.from) / WALK.step + 1 },
    (_, i) => WALK.from + i * WALK.step,
  ).flatMap((width, i) =>
    WALK.heights
      .filter((_, at) => at === i % WALK.heights.length)
      .map((height) => [width, height] as const),
  );
  // Each view renders once and is then resized: layout at a size depends only on CSS and the
  // page's `fitTable`, and rendering every view per size doubled the hook's cost. The sweep calls
  // `fitTable` itself after each resize (reading the box width forces layout, so it is exact);
  // waiting two frames for the page's resize observer instead cost 33 ms per size, most of the
  // hook step. That observer path is proven once, with real frames, right after the sweep.
  for (const layout of layouts) {
    await open(layout);
    for (const [width, height] of sizes) {
      await resize(width, height);
      await run("fitTable(false)");
      const room = await run<{
        boxHeight: number;
        window: number;
        overflows: boolean;
        grid: number;
        box: number;
        firstFigure: number;
        spills: string[];
        rowGap: number;
        misaligned: number;
        chrome: number;
        above: string[];
      }>(`(() => {
    const box = document.querySelector("section");
    const grid = document.querySelector("#matrix:not([hidden]) table") ?? document.querySelector("#list");
    return {
      boxHeight: box.clientHeight,
      window: innerHeight,
      overflows: box.scrollHeight > box.clientHeight,
      grid: Math.round(grid.getBoundingClientRect().width),
      box: box.clientWidth,
      // The first figure, measured on load before any scroll: a box can fill the window and still
      // start below it when the controls above take the whole first screen (a phone did).
      // A cell whose text runs past its track prints over its neighbour: the table's own width
      // never shows it (a nowrap input spilled over the call name at 1200 px). Every row counts:
      // rows offscreen are not laid out (content-visibility), so they are made visible for the
      // read and restored, or a spill further down the list would pass.
      spills: grid.id === "list"
        ? (() => {
            const rows = [...grid.querySelectorAll("tbody tr")];
            for (const tr of rows) tr.style.contentVisibility = "visible";
            const found = rows.flatMap((tr) => [...tr.children])
              .filter((c) => c.scrollWidth > c.clientWidth + 1)
              .map((c) => c.textContent.trim().slice(0, 40) + " (" + c.scrollWidth + ">" + c.clientWidth + "px " + c.outerHTML.slice(0, 80) + ")");
            for (const tr of rows) tr.style.contentVisibility = "";
            return found.slice(0, 10);
          })()
        : [],
      // Blank strip inside the rows: the rightmost cell of the first row ends short of the table.
      rowGap: grid.id === "list" && grid.querySelector("tbody tr")
        ? Math.round(grid.getBoundingClientRect().right - Math.max(...[...grid.querySelector("tbody tr").children].map((c) => c.getBoundingClientRect().right)))
        : 0,
      // Each heading sits over its values: cells whose left edge differs from their heading's (a
      // width cap kept History's row names inline under a heading on its own line).
      misaligned: (() => {
        const head = grid.id === "list" ? grid.querySelector("thead tr:last-child") : null;
        const row = head && grid.querySelector("tbody tr");
        if (!row || head.children.length !== row.children.length) return 0;
        const lefts = (tr) => [...tr.children].map((c) => Math.round(c.getBoundingClientRect().left));
        const [a, b] = [lefts(head), lefts(row)];
        return a.filter((x, i) => Math.abs(x - b[i]) > 2).length;
      })(),
      firstFigure: Math.round(grid.querySelector("tbody tr")?.getBoundingClientRect().bottom ?? Infinity),
      // Chrome above the table (navigation, title, help, controls): a third of the window spent
      // there made the view unusable, so the table starts above that line at every size.
      // Measured at the box the answer lives in, as the page's own fold decision (fitChrome)
      // measures it: a matrix caption naming the job is part of the answer, not chrome.
      chrome: Math.round(box.getBoundingClientRect().top),
      // On failure the reader needs WHAT pushes the figure down: the tallest blocks above it.
      above: [...document.querySelectorAll("header, nav, main > *, .split > *, section > *")]
        .filter((n) => n.getBoundingClientRect().bottom <= grid.getBoundingClientRect().top + 1 && n.offsetHeight > 24)
        .map((n) => (n.id || n.className || n.tagName) + " " + n.offsetHeight + "px: " + n.textContent.trim().slice(0, 90)),
    };
  })()`);
      // A box whose rows all fit is as tall as its rows; only a scrolling box can waste window.
      if (!(
        (!room.overflows || room.boxHeight > room.window * 0.7) &&
        room.box - room.grid < 24 &&
        room.spills.length === 0 &&
        room.rowGap < 24 &&
        room.misaligned === 0 &&
        // A row table never scrolls sideways: past the window its rows reflow into blocks. A pivot
        // matrix may: its columns are the data, one per value of a field.
        (layout.includes("view=matrix") || room.grid <= room.box + 2) &&
        room.firstFigure <= room.window &&
        room.chrome < room.window / 3
      ))
        cramped.push({ width, height, layout, ...room });
    }
  }
  check(
    "at every window size, phone to wide and short to tall, every tab shows a figure on the first screen and its table box fills the window",
    cramped.length === 0,
    cramped,
  );
  // The page reflows on its own when its box changes width, with no render in between: the sweep
  // above calls `fitTable` itself, so only this proves the resize observer drives it, both ways.
  const frames = `new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))`;
  const reflowed = `document.querySelector("section").classList.contains("reflow")`;
  await resize(2560, 1440);
  await open("tab=Throughput");
  await run(frames);
  const wide = await run<boolean>(reflowed);
  await resize(360, 640);
  await run(frames);
  const narrow = await run<boolean>(reflowed);
  await resize(2560, 1440);
  await run(frames);
  const widened = await run<boolean>(reflowed);
  check(
    "a window resize alone reflows the seven-column Throughput table on a phone and restores it when wide",
    !wide && narrow && !widened,
    { wide, narrow, widened },
  );
  await resize(1400, 1000);

  // A matrix cell lists exactly the rows it summarises, by both of its fields.
  await open("tab=Throughput&view=matrix&down=library&across=input");
  const cell = await run<{ down: string; across: string } | null>(`(() => {
    const td = document.querySelector("#matrix td.heat:not(:empty)");
    if (!td) return null;
    const tr = td.parentElement;
    // A cell's heading by position (data-column): with two heading lines, header cells do not
    // line up with body cells.
    const head = tr.closest("table").querySelector('thead th[data-column="' + (td.cellIndex - 1) + '"]');
    return { down: tr.dataset.heading, across: head.dataset.value };
  })()`);
  await click("#matrix td.heat:not(:empty)");
  const both = await run<string[]>(
    `[...new Set(active.rows.map((r) => r.axes.library + "|" + r.axes.input))]`,
  );
  check(
    "a matrix cell lists exactly its rows, in the row view",
    both.length === 1 &&
      both[0] === cell?.down + "|" + cell?.across &&
      !(await params()).includes("view=matrix"),
    { both, cell },
  );

  // The matrix shades only what the measure can compare, and orders rows by a column.
  // A figure comparable only within one value of a field (`measure.within`) never folds across it:
  // every matrix row's rows (by heading, and by tag when split) hold one value of the field, no
  // figure alone in its comparison is outlined as best, and the matrix still shades, so the
  // default view needs no choice before it ranks anything.
  // `fields` are the driver's own list of what must not mix, read from each row directly: a check
  // asking the page's `withinOf` would pass a page that forgot a field (one Delivery missing
  // from `measure.within` folded Frames with Final only and stayed green).
  const likeForLike = (down: string, fields: string[]) =>
    run<{
      rows: number;
      extraSplits: string[];
      lonelyTop: number;
      manyBests: number;
      mistinted: number;
      mixed: string[];
      shaded: number;
    }>(`(() => {
      const trs = [...document.querySelectorAll("#matrix tbody tr:not(.comparison)")];
      const mixed = [];
      // Per figure: the rows it folds, found by its row (heading, the row's split values, its
      // implementation) and its column (its Input value), must share one value of each
      // comparability field (data-row-fields names the ones the table splits rows by).
      const values = (fields, r) => fields.map((k) => [].concat(r.axes[k]).join(", ")).join(WITHIN);
      const across = new URLSearchParams(location.hash.slice(1)).get("across");
      for (const td of document.querySelectorAll("#matrix td.heat")) {
        if (td.textContent === "") continue;
        const tr = td.parentElement, table = td.closest("table"), band = td.closest("tbody");
        const rowFields = (band.dataset.rowFields || "").split(",").filter(Boolean);
        const head = table.querySelector('thead th[data-column="' + (td.cellIndex - 1) + '"]');
        const column = head.dataset.value;
        const under = active.rows.filter((r) => [].concat(r.axes[${JSON.stringify(down)}]).includes(tr.dataset.heading)
          && [].concat(r.axes[across]).includes(column)
          && (band.dataset.variant === "" || values(rowFields, r) === band.dataset.variant)
          && (tr.dataset.unit === undefined || r.axes[active.t.unit] === tr.dataset.unit));
        const kinds = new Set(under.map((r) => values(${JSON.stringify(fields)}, r)));
        if (kinds.size !== 1) mixed.push(tr.dataset.heading + " / " + column + " (" + [...kinds].join(", ") + ")");
      }
      // An outlined best must have had a rival in its column, in its own band (one comparison).
      const figures = [...document.querySelectorAll("#matrix td.heat")].filter((td) => td.textContent !== "");
      // Each figure's comparison: the figures of its own band (tbody) in its own column, grouped once.
      const comparisonOf = new Map();
      for (const band of Map.groupBy(figures, (td) => td.closest("tbody")).values())
        for (const column of Map.groupBy(band, (td) => td.cellIndex).values())
          for (const td of column) comparisonOf.set(td, column);
      const top = (td) => td.classList.contains("top");
      const lonelyTop = figures.filter((td) => top(td) && comparisonOf.get(td).length < 2).length;
      // One column of one band is one comparison: its outlined bests are one figure (ties allowed).
      // Rows of several runtimes interleaved in one table once outlined seven different "bests".
      const manyBests = figures.filter((td) => top(td)
        && comparisonOf.get(td).some((o) => top(o) && o.textContent !== td.textContent)).length;
      // The key's "an untinted figure has nothing to compare with": a figure with a peer in its band's
      // column is visibly tinted, a lone one not at all. Without a floor a band's weakest figure faded
      // to white, the same look as a lone best, which then read as the loser. 0.13 is the page's floor
      // (inspection-matrix.html, tint) and this bar at once: a lower bar let the floorless design
      // pass on the fixture, whose weakest ranked figure sits between 0.1 and 0.13 of its band's best.
      const tint = (td) => parseFloat(td.style.getPropertyValue("--h"));
      const mistinted = figures.filter((td) =>
        comparisonOf.get(td).length > 1 ? !(tint(td) >= 0.13) : !Number.isNaN(tint(td))).length;
      // The fields the bands split by: only the ones the probe was told decide a comparison. Bands
      // also split by runtime, input type and timed work once, scattering one caller job over
      // many one-row bands that ranked nothing.
      const splitBy = [...new Set([...document.querySelectorAll("#matrix tbody")]
        .flatMap((b) => (b.dataset.rowFields || "").split(",").filter(Boolean)))];
      return {
        rows: trs.length,
        extraSplits: splitBy.filter((k) => !${JSON.stringify(fields)}.includes(k)),
        lonelyTop,
        manyBests,
        mistinted,
        mixed,
        shaded: document.querySelectorAll("#matrix td.heat[style*='--h']").length,
      };
    })()`);
  await open("tab=History&view=matrix&down=input&across=call");
  const mixed = await likeForLike("input", ["runtime", "input"]);
  check(
    "History never ranks a lone observation or folds different inputs or runtimes",
    mixed.rows > 0 &&
      mixed.mixed.length === 0 &&
      mixed.shaded === 0 &&
      mixed.lonelyTop === 0 &&
      mixed.manyBests === 0,
    mixed,
  );
  await open(`tab=Throughput&view=matrix&down=library&across=input&${PLAIN}`);
  // The marks key promises a ring on the selected row. A selection always exists (the first row
  // when none is picked) and this matrix shows every row, so exactly one matrix row carries it.
  // Its shape against the leaders' outline is judged on a screenshot: a solid ring once read as
  // the fastest row.
  const ringedRows = await run<number>(
    `new Set([...document.querySelectorAll("#matrix td.here")].map((td) => td.parentElement)).size`,
  );
  check("The selection ring marks exactly one matrix row", ringedRows === 1, { ringedRows });
  // The reader sorts by clicking a column heading: it must rank, never filter (every column stays),
  // and a second click restores the order. Rows rank only inside their band, so the tables and
  // bands holding the column's figures must come first too, or a column empty in the top band sorts
  // rows nobody sees. Every column is clicked, since only some are empty on top, on the banded view
  // (Throughput, libraries by input) where that happens.
  await open("tab=Throughput&view=matrix&down=library&across=input");
  const columnsShown = `document.querySelectorAll("#matrix thead th[data-column]").length`;
  const columnsBefore = await run<number>(columnsShown);
  const sortable = await run<string[]>(
    `[...new Set([...document.querySelectorAll("#matrix thead th[data-column]")].map((th) => th.dataset.value))]`,
  );
  // Non-increasing: best first; an empty cell or band reads as -1, so it sorts after every figure.
  const descending = (xs: number[]) => xs.every((v, i) => i === 0 || (xs[i - 1] ?? 0) >= v);
  const best = (xs: number[]) => Math.max(-1, ...xs);
  const unsorted: { column: string; tables: number[][][] }[] = [];
  let heading = "";
  for (const column of sortable) {
    heading = `#matrix thead th[data-value=${JSON.stringify(column)}] button`;
    await click(heading);
    // Per table, per band (tbody), each row's figure in the column, -1 when none.
    const tables = await run<
      number[][][]
    >(`[...document.querySelectorAll("#matrix table")].map((table) => {
      const head = [...table.querySelectorAll("thead th[data-column]")].find((th) => th.dataset.value === ${JSON.stringify(column)});
      return [...table.tBodies].map((body) => [...body.rows].filter((tr) => !tr.classList.contains("comparison"))
        .map((tr) => head ? Number(tr.cells[Number(head.dataset.column) + 1].textContent.replaceAll(",", "")) || -1 : -1));
    })`);
    const rowsInOrder = tables.every((bands) =>
      bands.every((rows) => {
        const filled = rows.filter((v) => v >= 0);
        return descending(filled) && rows.slice(filled.length).every((v) => v === -1);
      }),
    );
    const bandsInOrder = tables.every((bands) => descending(bands.map((rows) => best(rows))));
    const tablesInOrder = descending(tables.map((bands) => best(bands.map((rows) => best(rows)))));
    const kept = (await run<number>(columnsShown)) === columnsBefore;
    if (!(rowsInOrder && bandsInOrder && tablesInOrder && kept)) unsorted.push({ column, tables });
  }
  check(
    "ordering by any column puts the tables, bands and rows holding its figures first, best first",
    sortable.length > 0 && unsorted.length === 0,
    { columns: sortable.length, unsorted: unsorted.slice(0, 2) },
  );
  await click(heading);
  check(
    "a second click on the ranked heading restores the default order",
    (await run<string>(`new URLSearchParams(location.hash.slice(1)).get("by") ?? ""`)) === "",
    null,
  );
  // A blank cell says why, from the unrated row's recorded reason: each word the matrix prints
  // must be the short form of the reason the page holds for that very pair.
  await open("tab=Throughput&view=matrix&down=library&across=input");
  const gaps = await run<{ cells: number; wrong: string[] }>(`(() => {
    // Each matrix table has its own columns: a cell's input is its own table's heading, found by
    // position (data-column), with the comparability values that split that column, if any.
    const headOf = (td) => td.closest("table").querySelector('thead th[data-column="' + (td.cellIndex - 1) + '"]');
    const values = (fields, r) => fields.map((k) => [].concat(r.axes[k]).join(", ")).join(WITHIN);
    const fieldsOf = (td, which) => (td.closest("tbody").dataset[which] || "").split(",").filter(Boolean);
    const wrong = [];
    // The row's own heading value, its band's fields when split by them, and its implementation when
    // it is one of ours (\`data-unit\`): read from the row's data, since a repeated heading shows
    // no chip and the heading cell's text also holds the tags.
    const at = (td) => {
      const tr = td.parentElement;
      const library = tr.dataset.heading;
      const head = headOf(td);
      const input = head.dataset.value;
      const of = (r) => r.axes.library === library && r.axes.input === input
        && (td.closest("tbody").dataset.variant === "" || values(fieldsOf(td, "rowFields"), r) === td.closest("tbody").dataset.variant)
        && (tr.dataset.unit === undefined || r.axes.call === tr.dataset.unit);
      return { name: library + "/" + input, of };
    };
    const cells = [...document.querySelectorAll("#matrix td.gap")];
    for (const td of cells) {
      const { name, of } = at(td);
      const owed = active.t.gaps.rows.filter(of);
      const shorts = owed.map((r) => throughput.VERDICTS[active.t.gaps.gap(r).kind].short);
      if (!shorts.includes(td.textContent)) wrong.push(name);
    }
    // A hatched "nothing owed" cell must hold no unrated row at all.
    for (const td of document.querySelectorAll("#matrix td.none")) {
      const { name, of } = at(td);
      if (active.t.gaps.rows.some(of)) wrong.push("owed " + name);
    }
    return { cells: cells.length, wrong };
  })()`);
  check(
    "each blank matrix cell names its recorded reason, and a hatched one was never owed",
    gaps.cells > 0 && gaps.wrong.length === 0,
    gaps,
  );
  // Throughput, the default view: bands only by what the caller gets and its delivery.
  const timed = await likeForLike("library", ["result", "delivery"]);
  check(
    "Throughput bands split only by what the caller gets and its delivery: no cell folds two, no lone winner, one best per column, only lone figures untinted, and it shades",
    timed.rows > 0 &&
      timed.extraSplits.length === 0 &&
      timed.mixed.length === 0 &&
      timed.lonelyTop === 0 &&
      timed.manyBests === 0 &&
      timed.mistinted === 0 &&
      timed.shaded > 0,
    timed,
  );
  // History declares no complete set of unmeasured rows, so no blank there may claim "never owed".
  await open("tab=History&view=matrix&down=runtime&across=input");
  const blanks = await run<{ none: number; blank: number }>(`({
    none: document.querySelectorAll("#matrix td.none").length,
    blank: document.querySelectorAll("#matrix td.blank").length,
  })`);
  check(
    // A blank must be present, or a page hatching every blank would pass on a matrix with none.
    "a tab without complete gaps draws no never-owed hatch on its blanks",
    blanks.none === 0 && blanks.blank > 0,
    blanks,
  );

  // One comparability rule for bars, the count line and the share view.
  await open("tab=Throughput");
  const mixedRates = await run<{ bars: boolean; line: string; named: string[] }>(`({
    bars: !document.querySelector("#list").classList.contains("no-bars"),
    line: document.querySelector("#range").textContent,
    named: [...document.querySelectorAll("#range button.act:not(.like)")].map((b) => b.textContent),
  })`);
  // One click on the line's own action must reach a comparable set: bars come back and the line
  // stops saying the ranks mix. The decision is tested, not the presence of a button.
  await click("#range button.like");
  const liked = await run<{ bars: boolean; line: string }>(`({
    bars: !document.querySelector("#list").classList.contains("no-bars"),
    line: document.querySelector("#range").textContent,
  })`);
  check(
    "rates over several kinds of result get no bars and no best, the line names the mixed fields, and one click ranks like with like",
    !mixedRates.bars &&
      mixedRates.line.includes("ranks mix") &&
      mixedRates.named.includes("Caller gets") &&
      !mixedRates.line.includes("best") &&
      liked.bars &&
      !liked.line.includes("ranks mix"),
    { mixedRates, liked },
  );
  await open(`tab=Throughput&${PLAIN}&input=${encodeURIComponent(VALID)}`);
  const oneRate = await run<{ bars: boolean; readers: string[]; listed: string[] }>(`({
    bars: !document.querySelector("#list").classList.contains("no-bars"),
    readers: [...document.querySelectorAll("aside table.rates tbody tr:not([hidden])")]
      .map(tr => tr.cells[0].textContent).sort(),
    listed: active.rows.map(r => r.cells[0]).sort(),
  })`);
  check(
    "on one comparable input the sidebar ranks exactly the filtered readers",
    oneRate.bars && oneRate.listed.length > 1 && isDeepStrictEqual(oneRate.readers, oneRate.listed),
    oneRate,
  );
  await open(
    `tab=Throughput&view=matrix&down=library&across=input&${PLAIN}&input=${encodeURIComponent(VALID)}&show=share`,
  );
  const shares = await run<{ leaders: string[]; full: string[]; other: string[] }>(`(() => {
    const cells = [...document.querySelectorAll("#matrix td.heat")];
    const names = cells => cells.map(td => td.parentElement.dataset.heading).sort();
    return {
      leaders: names(cells.filter(td => td.classList.contains("top"))),
      full: names(cells.filter(td => td.textContent === "100%")),
      other: names(cells.filter(td => td.textContent !== "100%")),
    };
  })()`);
  check(
    "only tied leaders show 100%, even when a slower reader rounds to the same rate",
    isDeepStrictEqual(shares.leaders, shares.full) &&
      (!fixture ||
        (isDeepStrictEqual(shares.leaders, ["partial-json-repair", "sonic-rs"]) &&
          shares.other.includes("serde_json"))),
    shares,
  );

  // A row's side (ours, every copy of a rival's engine included, or rival; `sideOf`) reads the
  // same on every surface. A surface that marked or ranked by its own rule (a name test, a third
  // "port" side) set our own copies against ours and ranked our own calls as History's best rival,
  // with every other check green.
  await open("tab=Throughput");
  // Every row must be reachable once rendering settles, including offscreen copies.
  // Check known fixture calls independently of the page's ownership labels.
  const marks = await run<{
    rendered: number;
    expected: number;
    wrong: number[];
    ours: string[];
  }>(`(() => {
    const trs = [...document.querySelectorAll("#rows tr")];
    const want = (r) => (r.side === "ours" ? "ours" : undefined);
    return {
      rendered: trs.length,
      expected: active.rows.length,
      wrong: trs.flatMap((tr, i) => (tr.dataset.side === want(active.rows[i]) ? [] : [i])),
      ours: trs.flatMap((tr, i) => tr.dataset.side === "ours" ? [active.rows[i].row.id] : []),
    };
  })()`);
  check(
    "every rendered row carries its own side's band, our copies of rival engines banded as ours",
    marks.rendered === marks.expected &&
      marks.wrong.length === 0 &&
      (!fixture || marks.ours.includes("port-yy")),
    marks,
  );
  // An intact DOM can still put a rate under the wrong reader. Check
  // the first visible row against the actual headers in both orientations.
  const aligned = (table: string) =>
    run<boolean>(`(() => {
    const table = document.querySelector(${JSON.stringify(table)});
    const headers = table.tHead.rows[0].cells;
    // The first figure row: a matrix band's strip row spans every column and heads none.
    const cells = table.querySelector("tbody tr:not(.comparison)").cells;
    return cells.length === headers.length && [...cells].every((cell, i) => {
      const {left, right, width} = cell.getBoundingClientRect();
      const heading = headers[i].getBoundingClientRect();
      return width > 0 && left >= heading.left - 1 && right <= heading.right + 1;
    });
  })()`);
  check("values sit under their row-view headings", await aligned("#list"), await params());
  await open("tab=Throughput&view=matrix&down=input&across=library");
  check(
    "swapping axes preserves the heading of each value",
    await aligned("#matrix table"),
    await params(),
  );
  await open("tab=Throughput&view=matrix&down=engine&across=input");
  const oursCell = await run<string | null>(`(() => {
    const rows = [...document.querySelectorAll("#matrix tbody tr:not(.comparison):not(.member)")];
    const tr = rows.find((row) => row.querySelector("th[data-side=ours]")
      && rows.some((other) => other !== row && other.dataset.heading === row.dataset.heading
        && other.closest("tbody") === row.closest("tbody")));
    const td = tr?.querySelector("td.heat:not(:empty)");
    if (!td) return null;
    td.id = "ours-cell";
    return "#ours-cell";
  })()`);
  if (oursCell === null)
    check("an Engine heading holding ours and a rival splits by side", false, null);
  else {
    await click(oursCell);
    check(
      "the ours row of a split heading lists only ours, so the rival's figure never covers it",
      (await params()).includes("side=Ours") &&
        (await run<boolean>(
          `active.rows.length > 0 && active.rows.every((r) => r.side === "ours")`,
        )),
      await params(),
    );
  }
  // A library group names the calls behind each figure on expansion. Folded with
  // nothing saying so, "partial-json-repair" showed its yyjson copy's rate on clean and its Sonic
  // copy's on json5 as the package's, with the public `parse` nowhere. Expectations come from the
  // rows themselves, never from the page's grouping code.
  const groupsOf = `(() => {
    const members = new Map();
    // Unrated rows count where the filters keep them, as the table's own rows do.
    const unrated = (active.t.gaps?.rows ?? []).filter((r) => facets.matches(r.axes, active.selection, active.t.keys));
    // A Library is a group only where one Input holds several of its readers: a cell folds them.
    const cells = new Map(), folds = new Set();
    for (const r of [...active.rows, ...unrated]) {
      members.set(r.axes.library, (members.get(r.axes.library) ?? new Set()).add(r.axes.call));
      const cell = (cells.get(r.axes.library + "|" + r.axes.input) ?? new Set()).add(r.axes.call);
      cells.set(r.axes.library + "|" + r.axes.input, cell);
      if (cell.size > 1) folds.add(r.axes.library);
    }
    const rated = new Map();
    for (const r of active.rows) rated.set(r.axes.library, (rated.get(r.axes.library) ?? new Set()).add(r.axes.call));
    return { members, rated, folds };
  })()`;
  await open(`tab=Throughput&view=matrix&down=library&across=input&${SOURCE_NUMBERS}`);
  const folded = await run<{ groups: number; wrong: string[]; members: number }>(`(() => {
    const { members, folds } = ${groupsOf};
    const trs = [...document.querySelectorAll("#matrix tbody tr:not(.comparison)")];
    const wrong = [];
    for (const tr of trs) {
      const n = folds.has(tr.dataset.heading) ? (members.get(tr.dataset.heading)?.size ?? 0) : 0;
      const toggle = tr.querySelector("th .group-toggle");
      // The row must say how many implementations it folds; its wording is the page's to choose.
      if (n > 1 && !new RegExp("\\\\b" + n + "\\\\b").test(toggle?.textContent ?? "")) wrong.push(tr.dataset.heading + ": " + toggle?.textContent);
      if (n < 2 && toggle) wrong.push(tr.dataset.heading + " has a toggle for one implementation");
    }
    return { groups: trs.filter((tr) => tr.querySelector("th .group-toggle")).length, wrong, members: trs.filter((tr) => tr.classList.contains("member")).length };
  })()`);
  check(
    "folded: each Library holding several implementations is one row saying how many it folds",
    folded.groups > 0 && folded.wrong.length === 0 && folded.members === 0,
    folded,
  );
  await open(`tab=Throughput&view=matrix&down=library&across=input&${SOURCE_NUMBERS}&each=all`);
  const expanded = await run<{
    missing: string[];
    notBest: string[];
    unmarked: string[];
    banded: string[];
  }>(`(() => {
    const { rated } = ${groupsOf};
    const trs = [...document.querySelectorAll("#matrix tbody tr:not(.comparison)")];
    const missing = [], notBest = [], unmarked = [], banded = [], tied = [];
    // A heading and a member read as ours exactly when every row under them is ours, from the rows.
    const unrated = (active.t.gaps?.rows ?? []).filter((r) => facets.matches(r.axes, active.selection, active.t.keys));
    for (const tr of trs) {
      const under = [...active.rows, ...unrated].filter((r) => r.axes.library === tr.dataset.heading && (tr.dataset.unit === undefined || r.axes.call === tr.dataset.unit));
      const ours = under.length > 0 && under.every((r) => r.side === "ours");
      const tag = tr.querySelector("th .side-tag.unit");
      if ((tr.cells[0].dataset.side === "ours") !== ours || (tag !== null && tag.classList.contains("side-ours") !== ours))
        banded.push(tr.dataset.heading + " / " + (tr.dataset.unit ?? "best"));
    }
    const num = (td) => Number(td.textContent.replaceAll(",", ""));
    for (const tr of trs) {
      if (!tr.querySelector("th .group-toggle")) continue;
      const lib = tr.dataset.heading;
      const kids = trs.filter((k) => k.classList.contains("member") && k.dataset.heading === lib);
      const named = new Set(kids.map((k) => k.dataset.unit));
      for (const call of rated.get(lib) ?? []) if (!named.has(call)) missing.push(lib + " / " + call);
      [...tr.cells].forEach((td, i) => {
        if (i === 0 || !td.classList.contains("heat") || td.textContent === "") return;
        const best = Math.max(...kids.map((k) => k.cells[i]).filter((c) => c.classList.contains("heat") && c.textContent !== "").map(num));
        if (best !== num(td)) notBest.push(lib + " col " + i + ": " + td.textContent + " vs " + best);
        const marked = kids.filter(k => k.cells[i].classList.contains("won"));
        if (!marked.length || marked.some(k => num(k.cells[i]) !== best)) unmarked.push(lib + " col " + i);
        if (marked.length === 2) tied.push(lib);
      });
      // The controlled library has two distinct calls tied on the clean document.
      if (${fixture} && lib === "partial-json-repair" && !tied.includes(lib))
        unmarked.push("missing tied call in " + lib);
    }
    return { missing, notBest, unmarked, banded };
  })()`);
  check(
    "expanded: every rated implementation has a named row, each group figure is its best member's, that member is underlined, and group and member rows read as ours exactly when every row under them is",
    expanded.missing.length === 0 &&
      expanded.notBest.length === 0 &&
      expanded.unmarked.length === 0 &&
      expanded.banded.length === 0,
    expanded,
  );
  // A reader finds a Library by its name, so every row it splits into (Work timed and Returns,
  // side, implementation) sits under its one heading, in every order but a ranking by one
  // column. Two sorts that each kept their own split together once scattered a Library into one
  // block per Delivery across the whole matrix.
  for (const order of ["", "&by=name"]) {
    await open("tab=Throughput&view=matrix&down=library&across=input&each=all" + order);
    // Per band: a Library in two jobs or two comparisons has one block of rows in each.
    const scattered = await run<
      string[]
    >(`[...document.querySelectorAll("#matrix tbody")].flatMap((band) => {
      const headings = [...band.querySelectorAll("tr:not(.comparison)")].map((tr) => tr.dataset.heading);
      return [...new Set(headings)].filter((h) => headings.lastIndexOf(h) - headings.indexOf(h) + 1 !== headings.filter((x) => x === h).length);
    })`);
    check(
      "each Library's rows sit together under one heading" + (order ? " (by name)" : ""),
      scattered.length === 0,
      scattered,
    );
  }
  // One table per job, read from the figures the page shows: in each table the rows and columns
  // holding figures connect (some row reaches every other through shared columns), and no input
  // heads two tables. One grid over document parsers and stream readers was a staircase of two
  // populations that never met, mostly blanks; a table per row would split one comparison.
  await open("tab=Throughput&view=matrix&down=library&across=input");
  const jobs = await run<{
    tables: number;
    apart: number[];
    shared: string[];
    heads: string[][];
  }>(`(() => {
    const tables = [...document.querySelectorAll("#matrix table")];
    const apart = [];
    const seen = new Map();
    const heads = [];
    tables.forEach((table, i) => {
      // Connected per band: each band is one comparison sharing the job's columns.
      for (const band of table.tBodies) {
      const parent = new Map();
      const find = (n) => { while (parent.get(n) !== n) n = parent.get(n); return n; };
      for (const tr of band.rows)
        for (const td of tr.querySelectorAll("td.heat")) {
          if (td.textContent.trim() === "") continue;
          const a = "r" + tr.rowIndex, b = "c" + td.cellIndex;
          for (const n of [a, b]) if (!parent.has(n)) parent.set(n, n);
          parent.set(find(a), find(b));
        }
      const roots = new Set([...parent.keys()].map(find));
      if (roots.size > 1) apart.push(i);
      }
      // Each column's Input value from its heading button, in column order (data-column): with
      // two heading lines, DOM order is not column order.
      heads.push(
        [...table.querySelectorAll("thead th[data-column]")]
          .sort((a, b) => a.dataset.column - b.dataset.column)
          .map((th) => th.dataset.value ?? ""),
      );
      // An input heads exactly ONE column in the whole matrix: every comparison of a job is a band
      // under that column, and jobs never share an input. Keyed on anything more (a caption, a
      // band's values), one table per comparison passed: each table's key differed, while the
      // reader saw the same input at a different x and width in each.
      const key = "";
      for (const name of new Set(heads[i])) seen.set(key + name, [...(seen.get(key + name) ?? []), i]);
    });
    return { tables: tables.length, apart, heads, shared: [...seen].filter(([, at]) => at.length > 1).map(([n]) => n) };
  })()`);
  check(
    "each matrix band is one comparison: its figures connect, and no input heads two tables",
    jobs.tables > 1 && jobs.apart.length === 0 && jobs.shared.length === 0,
    jobs,
  );
  // The same with one library searched: tables inferred from shared figures split our own JSON
  // Lines figure into a third "whole document" table once no other library linked it to the
  // documents. Each kind of work is one table whatever the filter.
  await open("tab=Throughput&view=matrix&down=library&across=input&q=partial-json-repair");
  const captions = await run<string[]>(
    `[...document.querySelectorAll("#matrix table caption")].map((c) => c.textContent)`,
  );
  check(
    "a searched library's figures for one kind of work sit in one table",
    captions.length > 1 && new Set(captions).size === captions.length,
    captions,
  );
  // Input columns follow the producers' order (`inputNames` rank), read from the drawn headers: by
  // name, `stream-1m` led `stream-4k` and `stream-34k`, so a reader scanning by size read backwards.
  // The stored data is untyped JSON; only its byte sizes name the stream inputs.
  const fed = (data as { local?: { bytes?: Record<string, number> } }).local?.bytes;
  const inputRank = (label: string) => inputNames(fed).ofLabel(label)?.rank;
  const misordered = jobs.heads.filter((names) => {
    const ranks = names.map((name) => inputRank(name) ?? -1);
    return ranks.some((rank, at) => at > 0 && rank < (ranks[at - 1] ?? -1));
  });
  check(
    "matrix Input columns run in the producers' order (documents, then streams small to large)",
    jobs.heads.flat().every((name) => inputRank(name) !== undefined) && misordered.length === 0,
    misordered.length > 0 ? misordered : jobs.heads,
  );
  // Reader columns already separate a Library's implementations: each cell holds one, so no row
  // may expand into rows repeating its own figures, even with every group open.
  await open("tab=Throughput&view=matrix&down=library&across=call&each=all");
  const separated = await run<{ rows: number; toggles: number; members: number }>(`({
    rows: document.querySelectorAll("#matrix tbody tr:not(.comparison)").length,
    toggles: document.querySelectorAll("#matrix .group-toggle").length,
    members: document.querySelectorAll("#matrix tr.member").length,
  })`);
  check(
    "columns that separate implementations need no duplicate member rows",
    separated.rows > 0 && separated.toggles === 0 && separated.members === 0,
    separated,
  );
  await open("tab=History");
  // A fast copy, a slower external peer and a frame-only observation
  // distinguish wrong ownership, missing evidence and a missing comparison.
  if (fixture) {
    const history = await run<boolean>(`(() => {
      const rows = tabs.History.rows;
      const clean = rows.find(r => r.test === "clean" && r.values.some(([id]) => id === "port-yy"));
      const js = rows.find(r => r.test === "clean" && r.values.some(([id]) => id === "JSON.parse"));
      const stream = rows.find(r => r.values.some(([id, rate]) => id === "jsonriver" && rate != null));
      const missing = rows.find(r => r.test === "jsonc" && r.runner === "bun 1.4.5");
      const conflict = tabs.Throughput.absent.find(r => r.id === "port-yy" && r.job === "jsonc");
      return clean?.values.some(([id, rate]) => id === "jiter" && rate == null) &&
        conflict?.rate === null && conflict.absent?.kind === "unverified" &&
        missing && missing.cells[3] == null && missing.cells[4] == null &&
        clean?.cells[3]?.value === 2 && clean.cells[4] == null && js?.cells[4]?.value === 1 &&
        stream && stream.cells[3] == null && stream.cells[4] == null;
    })()`);
    check(
      "History keeps empty jobs and excludes our copies and unverified frames from rival leads",
      history,
      history,
    );
    const stale = await run<boolean>(`(() => {
      const archived = tabs["Rust costs"].rows.filter(r => r.x?.gap != null);
      return archived.length > 0 && archived.every(r => r.cells[5] == null);
    })()`);
    check("Rust costs withhold archived ratios without a measured peer", stale, stale);
    await open("tab=Rust%20costs");
    const owned = await run<Record<string, string>>(`Object.fromEntries(
      [...document.querySelectorAll('#rows tr')].map((tr,i) =>
        [active.rows[i].spec, tr.dataset.side ?? 'rival']))`);
    check(
      "Rust costs keep copies and lean calls on our side even when an external call leads a row",
      owned["serde_json:file/pass1"] === "rival" &&
        owned["ours:file/pass1"] === "ours" &&
        owned["port-yy:file/pass1"] === "ours",
      owned,
    );
  } else {
    // History shows the accepted baseline as it is on disk, never the copy the page block was
    // built with: that copy kept History on Bun 1.4.5 / 1.3.14 after the 1.5.0 baseline landed.
    const hosts = new Set(Object.keys(await readBaseline()));
    const runners = await run<string[]>(`[...new Set(tabs.History.rows.map((r) => r.runner))]`);
    const stale = runners.filter((runner) => !hosts.has(runner));
    check(
      "History shows only runtimes in the accepted baseline",
      runners.length > 0 && stale.length === 0,
      stale,
    );
  }

  // Every tab: a sidebar value keeps only rows holding it, and both views render, so a field the
  // page cannot read throws into "the page threw nothing" below (the fixture's intended alarm).
  for (const tab of await run<string[]>(`Object.keys(tabs)`)) {
    await open("tab=" + encodeURIComponent(tab));
    const { axis, value } = await run<{ axis: string; value: string }>(
      `({ ...document.querySelector("aside dl.fields button.v").dataset })`,
    );
    await click("aside dl.fields button.v");
    check(
      tab + ": a sidebar field keeps only rows holding its value",
      await run<boolean>(
        `active.rows.length > 0 && active.rows.every((r) => [].concat(r.axes[${JSON.stringify(axis)}]).includes(${JSON.stringify(value)}))`,
      ),
      { axis, value },
    );
    await open("tab=" + encodeURIComponent(tab) + "&view=matrix");
  }
  /* oxlint-enable eslint/no-await-in-loop */
  const errors = await run<string[]>("globalThis.__errors");
  check("the page threw nothing", errors.length === 0, errors);
  // Versions are derived at render from the pins at the measured revision (`versionsOf`); a broken
  // read leaves every row blank without any error, so the rows themselves are asked.
  const unversioned = await run<string[]>(
    "(tabs.Throughput?.absent ?? []).filter((r) => r.reader && r.version === '').map((r) => r.host + ' ' + r.id)",
  );
  check("every registered row names its library version", unversioned.length === 0, unversioned);
} finally {
  await view.close();
}
if (failed) process.exitCode = 1;
