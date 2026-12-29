// SPDX-License-Identifier: Apache-2.0
/**
 * Screenshots the evidence explorer at a phone, a laptop and a wide width (`scripts/rust/AGENTS.md`:
 * every view must hold at every window size) before a report page counts as done, and reports
 * blocking by action.
 *
 *     bun scripts/rust/screenshot.ts [Tab …]    (default: Throughput History)
 *     bun scripts/rust/screenshot.ts "Throughput?view=matrix"   a tab in exactly that state (nothing an earlier target left)
 *     bun scripts/rust/screenshot.ts 'Throughput!#facets [data-axis=call] summary'   then a click
 *     bun scripts/rust/screenshot.ts 'Throughput!<menu summary>~<menu row>'   then a hover
 *     bun scripts/rust/screenshot.ts 'Throughput?view=matrix~#matrix table + table'   scrolled to it
 *
 * A page error (an exception or rejection anywhere in the page) fails the run.
 *
 * Why a project script: a scratch script outside the repository resolves `playwright-core` to the
 * newest release Bun auto-installs, whose browser build is not the one installed for the pinned
 * version, so every agent that hand-rolled this lost a run. `openBrowser` is the one Chromium
 * session the benchmarks use too.
 *
 * PNGs go to `evidence/screenshots/<target>.png`. Each run empties that folder first: a file is
 * named after its target, so captures of other targets from earlier runs would pile up and show an
 * older page beside the current one, read as current. The folder holds exactly this run's shots. The
 * measurement covers handlers and animation callbacks through layout, plus observed browser
 * long tasks. Settlement includes waiting for frames. None of these measures GPU paint.
 */
import { existsSync, mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { openBrowser } from "../browser";
import { reportData, writePage } from "./inspection";

const root = join(import.meta.dirname, "..", "..");
// Re-render the stored data with the CURRENT code before capturing (`reportData`): a capture of the
// page as stored shows whatever code last wrote it, so a change looked absent, or a fixed defect
// still present, until someone remembered `bun run report`.
const page = await writePage(await reportData());
const out = join(root, "evidence", "screenshots");
// Every view must hold at every window size, so by default each target is captured at a phone, a
// laptop and a wide desktop width: one default width made every review a review of that size, and
// layouts got tuned to it. `--width=N` captures one width only (a user's reported window). PNG
// names end in `@<width>`.
const widthArg = process.argv.find((arg) => arg.startsWith("--width="));
const widths =
  widthArg === undefined ? [390, 1000, 1920] : [Number(widthArg.slice("--width=".length))];
if (!widths.every((w) => Number.isInteger(w) && w >= 200))
  throw new Error(`screenshot: bad ${String(widthArg)}`);
const named = process.argv.slice(2).filter((arg) => arg !== widthArg);
// Any other flag was taken as a tab name and died later with a stack trace (`--fixture`, which
// only `explorer-check.ts` has): refuse it here and say what this tool takes.
const unknownFlag = named.find((arg) => arg.startsWith("-"));
if (unknownFlag !== undefined)
  throw new Error(
    `screenshot: unknown flag ${unknownFlag}. Takes only --width=N and targets (Tab?params!click~hover); it always renders the stored real capture. For fixture data run explorer-check.ts --fixture.`,
  );
const tabs = named.length > 0 ? named : ["Throughput", "History"];
// Each run keeps only its own images, so the folder never grows; say so, because a second run
// otherwise deletes the first run's images while their printed paths still look valid.
const earlier = existsSync(out) ? readdirSync(out).length : 0;
if (earlier > 0)
  console.log(
    `screenshot: removed ${earlier} earlier image(s) from ${out}; render every target you need in one run`,
  );
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

const view = await openBrowser("chrome");
try {
  const resize = (width: number) =>
    view.cdp("Emulation.setDeviceMetricsOverride", {
      width,
      height: 900,
      deviceScaleFactor: 1,
      mobile: false,
    });
  // Collect page errors from the first script on: a render that throws leaves a half-drawn page
  // whose screenshot looks plausible, so an error fails the run instead of passing it silently.
  // This CDP session is not Playwright's own: without Page.enable it registers nothing.
  await view.cdp("Page.enable");
  await view.cdp("Page.addScriptToEvaluateOnNewDocument", {
    source: `globalThis.__errors = [];
      addEventListener("error", (e) => __errors.push(String(e.error?.stack ?? e.message)));
      addEventListener("unhandledrejection", (e) => __errors.push(String(e.reason?.stack ?? e.reason)));`,
  });
  await view.navigate("file://" + page);
  await view.evaluate(`globalThis.__long = [];
    // Measure the page's animation callbacks through layout. Use the original
    // frame request for the observer so it never measures its own wait.
    globalThis.__frame = requestAnimationFrame.bind(window);
    globalThis.requestAnimationFrame = fn => __frame(time => {
      const start = performance.now();
      fn(time);
      void document.body.offsetHeight;
      globalThis.__peak = Math.max(globalThis.__peak, performance.now() - start);
    });
    new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) globalThis.__long.push(entry.duration);
    }).observe({ type: "longtask" });`);
  // One page, one tab at a time: a switch measured while another renders would time both.
  /* oxlint-disable eslint/no-await-in-loop */
  // Width outermost: a resize mid-target would leave a hover pointer at the old layout's position.
  for (const width of widths) {
    await resize(width);
    for (const target of tabs) {
      // `Tab?view=matrix&down=library` opens the tab, then applies those URL parameters on top, so a
      // view reached only through controls (a matrix, a filter, a selection) can be captured too.
      // `…!selector` clicks that element last, for a state no URL holds: an open field menu, whose
      // value list is where a collapsed name column once hid every value's name.
      // `…~selector` then moves a real pointer onto that element (CSS `:hover` follows only real
      // input), for controls shown on hover only, such as a menu row's "only" and "hide". The two
      // marks split the argument, so a selector here cannot use the `~` combinator or a `!`.
      // Every target starts at the top of the page: on one page, a target after a `~` scroll was
      // captured at the earlier target's scroll position, so three different targets gave three
      // copies of one image, each read as its own state.
      await view.evaluate("scrollTo(0, 0)");
      const [beforeHover = target, hovered] = target.split("~");
      const [address = beforeHover, clicked] = beforeHover.split("!");
      const [tab = address, query] = address.split("?");
      // Include layout for each action. Chrome's long tasks start at 50 ms,
      // so the observer alone misses blocks above the 32 ms limit.
      // A tab click restores its previous view before the target URL is applied.
      // A single peak for both can charge an expensive matrix to a cheap row view.
      const blocks: string[] = [];
      const record = (name: string, ms: number) => {
        blocks.push(
          `${name} ${ms.toFixed(1)} ms${ms > 32 ? " (error)" : ms > 8 ? " (warning)" : ""}`,
        );
        if (ms > 32) process.exitCode = 1;
      };
      const action = async (name: string, body: string) => {
        const { handler, batch, total } = (await view.evaluate(`(async () => {
      globalThis.__peak = 0;
      const start = performance.now();
      ${body}
      void document.body.offsetHeight;
      const handler = performance.now() - start;
      while (document.querySelector('[aria-busy="true"]')) await new Promise(__frame);
      return {handler, batch: globalThis.__peak, total: performance.now() - start};
    })()`)) as { handler: number; batch: number; total: number };
        record(name, handler);
        if (batch) {
          record("slowest batch", batch);
          blocks.push(`settled in ${total.toFixed(1)} ms`);
        }
      };
      await action(
        "tab",
        `
      globalThis.__long = [];
      const button = [...document.querySelectorAll("nav button")]
        .find(b => b.textContent.trim() === ${JSON.stringify(tab)});
      if (!button) throw new Error(${JSON.stringify(tab + ": missing tab")});
      button.click();
    `,
      );
      // A target with parameters names its whole state: they replace everything an earlier target on
      // this one page left (a search, a view, filters), keeping only the tab. Merged, a stale `q=` or
      // `view=` silently decided the capture. A key given twice in the target keeps both. A bare
      // `Tab` target still restores the tab as left, which is the restoration the timing measures.
      if (query !== undefined)
        await action(
          "URL",
          `
        // Only the tab survives: merged onto the view the tab click restored, \`Throughput?wide=1\` after
        // a matrix target on the same page captured the matrix, read as the row view it named.
        const params = new URLSearchParams();
        params.set("tab", new URLSearchParams(location.hash.slice(1)).get("tab") ?? "");
        for (const [key, value] of new URLSearchParams(${JSON.stringify(query)})) params.append(key, value);
        history.pushState(null, "", "#" + params);
        dispatchEvent(new PopStateEvent("popstate"));
      `,
        );
      if (clicked !== undefined) {
        await action(
          "click",
          `
        const node = document.querySelector(${JSON.stringify(clicked)});
        if (!node) throw new Error(${JSON.stringify(target + ": missing click target")});
        node.click();
      `,
        );
        await view.evaluate("new Promise(__frame)"); // menu placement
      }
      if (hovered !== undefined) {
        const at = (await view.evaluate(`(() => {
        const node = document.querySelector(${JSON.stringify(hovered)});
        if (!node) return null;
        // An element below the 900 px fold got a pointer outside the window, so the capture showed
        // neither the hover nor the element; scrolling it into view also lets \`~\` show any part of
        // a long page (a second matrix table).
        node.scrollIntoView({ block: "nearest" });
        const r = node.getBoundingClientRect();
        return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
      })()`)) as { x: number; y: number } | null;
        if (at === null) throw new Error(`${target}: nothing matches ${hovered} to hover`);
        await view.cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x: at.x, y: at.y });
        await view.evaluate(`new Promise((done) => requestAnimationFrame(() => done()))`);
      }
      const { data } = await view.cdp("Page.captureScreenshot", { format: "png" });
      const file = join(out, `${target.replaceAll(/[^\w-]+/gu, "-")}@${String(width)}.png`);
      writeFileSync(file, Buffer.from(data, "base64"));
      const longest = (await view.evaluate("Math.max(0, ...globalThis.__long)")) as number;
      if (longest) record("browser long task", longest);
      console.log(`${target}: ${file} · ${blocks.join(" · ")}`);
      // Read over CDP: the collector was installed through this same session.
      const { result } = (await view.cdp("Runtime.evaluate", {
        expression: "globalThis.__errors?.splice(0) ?? ['error collector missing']",
        returnByValue: true,
      })) as { result: { value: string[] } };
      const errors = result.value;
      if (errors.length > 0) {
        console.error(`${target}: the page threw:\n${errors.join("\n")}`);
        process.exitCode = 1;
      }
    }
  }
  /* oxlint-enable eslint/no-await-in-loop */
} finally {
  await view.close();
}
