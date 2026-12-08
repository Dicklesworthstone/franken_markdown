import { FlowReaderView, readFlowDocument } from "../flow-reader.js";
import { node, ReadingSession } from "./flow_reading_fixtures.mjs";

const assert = (value, label) => {
  if (!value) throw new Error(label);
};
const throws = (fn, code) => {
  try {
    fn();
  } catch (error) {
    assert(error.code === code, `expected ${code}, got ${error.code}`);
    return;
  }
  throw new Error(`expected ${code}`);
};
export async function run() {
  const results = [],
    root = document.createElement("article");
  document.body.append(root);
  const test = async (name, fn) => {
    const view = new FlowReaderView(root);
    try {
      await fn(view);
      results.push(name);
    } finally {
      view.dispose();
    }
  };
  try {
    await test("real semantic heading/table/list/code DOM uses only engine reading text", async (view) => {
      const s = new ReadingSession([
        node("heading", "Guide", { level: 2 }),
        node("table-header-row", "A | B", {
          children: [node("table-header-cell", "A"), node("table-header-cell", "B")],
        }),
        node("table-row", "one | two", {
          children: [node("table-cell", "one"), node("table-cell", "two")],
        }),
        node("list-item", "first"),
        node("list-item", "second"),
        node("code-block", "  a\n    b"),
        node("image", "Diagram description"),
      ]);
      view.render(await readFlowDocument(s));
      assert(root.querySelector("h2")?.textContent === "Guide", "heading level");
      assert(
        root.querySelectorAll("table").length === 1 &&
          root.querySelectorAll("thead th[scope=col]").length === 2,
        "table header association",
      );
      assert(
        root.querySelectorAll("tbody td").length === 2 &&
          root.querySelectorAll("[role=list] > [role=listitem]").length === 2,
        "rows and list semantics",
      );
      assert(
        root.querySelector("pre code")?.textContent === "  a\n    b",
        "literal code whitespace",
      );
      assert(
        !root.textContent.includes("A | B") && !root.textContent.includes("one | two"),
        "no duplicated row summary",
      );
      assert(
        root.querySelector("figcaption")?.textContent === "Image: Diagram description",
        "image transcript without fetch",
      );
    });
    await test("merged table headers and body cells retain the authored column grid", async (view) => {
      const session = new ReadingSession([
        node("table-header-row", "Group | Right", { children: [
          node("table-header-cell", "Group", { columnSpan: 2 }), node("table-header-cell", "Right"),
        ] }),
        node("table-row", "A | Joined", { children: [
          node("table-cell", "A"), node("table-cell", "Joined", { columnSpan: 2 }),
        ] }),
      ]);
      view.render(await readFlowDocument(session));
      const [header, body] = root.querySelector("table").rows;
      assert(header.cells.length === 2 && header.cells[0].colSpan === 2 &&
        header.cells[1].textContent === "Right" && header.cells[1].colSpan === 1, "header grid");
      assert(body.cells.length === 2 && body.cells[0].colSpan === 1 &&
        body.cells[1].colSpan === 2 && body.cells[1].textContent === "Joined", "body grid");
    });
    await test("glossaries expose terms, aliases and multi-image descriptions inside their list item", async view => {
      const listPath = [{ listId: "1", ordered: false, start: "1", itemIndex: 0, task: null }];
      const part = (role, text, partIndex, kind, listId = "2") => node(role, text, {
        listPath, definitionPart: { listId, partIndex, kind },
      });
      const doc = await readFlowDocument(new ReadingSession([
        node("list-item", "Hardware", { listPath }),
        part("paragraph", "CPU", 0, "term"), part("paragraph", "Processor", 1, "term"),
        part("paragraph", "Central unit", 2, "description"),
        part("image", "Front", 3, "description"), part("image", "Rear", 3, "description"),
        part("paragraph", "RAM", 0, "term", "3"), part("paragraph", "Memory", 1, "description", "3"),
      ]));
      view.render(doc);
      const [first, second] = root.querySelectorAll("ul > li > dl");
      assert(first.children.length === 4 && second.children.length === 2, "two independent lists");
      assert([...first.children].map(el => el.localName).join() === "dt,dt,dd,dd", "term and description roles");
      assert(first.lastChild.querySelectorAll("figure").length === 2, "both figures belong to one description");
      assert(view.selectMatch(doc.find("Central").matches[0]) === "Central", "source text remains selectable");
    });
    await test("empty descriptions separate term groups without creating a displayed blank line", async view => {
      const part = (text, partIndex, kind) => node("paragraph", text, {
        definitionPart: { listId: "1", partIndex, kind },
      });
      const doc = await readFlowDocument(new ReadingSession([
        part("First", 0, "term"), part("", 1, "description"), part("Second", 2, "term"),
        part("meaning", 3, "description"), part("", 4, "description"),
      ]));
      view.render(doc);
      const parts = [...root.querySelector("dl").children];
      assert(parts.map(el => el.localName).join() === "dt,dd,dt,dd,dd", "each term owns its definitions");
      assert([parts[1], parts[4]].every(el => !el.textContent && el.getBoundingClientRect().height === 0),
        "empty descriptions have no ink or line box");
      assert(root.textContent === "FirstSecondmeaning", "no synthetic text");
    });
    await test("untrusted HTML/URL-looking text is inert; no generated links, images or scripts", async (view) => {
      globalThis.readerExecuted = false;
      const payload =
        '<img src="https://invalid.example/private" onerror="readerExecuted=true"><script>readerExecuted=true</script>';
      view.render(
        await readFlowDocument(
          new ReadingSession([node("paragraph", payload), node("image", payload)]),
        ),
      );
      assert(!root.querySelector("img,script,a,iframe,style"), "no active markup");
      assert(
        root.querySelector("p").textContent === payload && !globalThis.readerExecuted,
        "literal payload",
      );
    });
    await test("native DOM Range selects exact Unicode search text for ordinary browser copying", async (view) => {
      const snapshot = await readFlowDocument(
        new ReadingSession([node("paragraph", "a😀bc and second")]),
      );
      view.render(snapshot);
      const match = snapshot.find("😀b").matches[0];
      assert(
        view.selectMatch(match) === "😀b" && document.getSelection().toString() === "😀b",
        "exact native selection",
      );
      assert(root.contains(document.activeElement), "focus stays in reader");
      view.render(snapshot);
      assert(
        document.getSelection().toString() === "😀b",
        "same snapshot preserves native selection",
      );
    });
    await test("foreign-session/forged matches cannot select text with coincident revision tokens", async (view) => {
      const snapshot = await readFlowDocument(new ReadingSession()),
        other = await readFlowDocument(new ReadingSession());
      view.render(snapshot);
      throws(() => view.selectMatch(other.find("text").matches[0]), "INVALID_ARGUMENT");
      throws(() => view.selectMatch({ ...snapshot.find("text").matches[0] }), "INVALID_ARGUMENT");
    });
    await test("stale geometry is unusable while the last successful readable DOM remains intact", async (view) => {
      const s = new ReadingSession(),
        snapshot = await readFlowDocument(s);
      view.render(snapshot);
      const before = root.firstChild;
      s.reflow();
      throws(() => view.focusNode(0), "STALE_LAYOUT");
      throws(() => view.render(snapshot), "STALE_LAYOUT");
      assert(
        root.firstChild === before && root.textContent === "text",
        "prior readable content retained",
      );
      view.render(await readFlowDocument(s));
      assert(view.focusNode(0).layoutRevision === "2", "new layout re-enables navigation");
    });
    await test("nested engine structures and separate table source spans keep distinct DOM ownership", async (view) => {
      const cell = () => node("table-cell", "cell");
      const s = new ReadingSession([
        node("blockquote", "summary", { children: [node("paragraph", "quoted")] }),
        node("table-row", "cell", { children: [cell()] }),
        node("table-row", "cell", {
          enclosingSourceSpan: { startByte: 20, endByte: 40 },
          children: [cell()],
        }),
      ]);
      view.render(await readFlowDocument(s));
      assert(root.querySelector("blockquote > p")?.textContent === "quoted", "nested paragraph");
      assert(
        !root.textContent.includes("summary") && root.querySelectorAll("table").length === 2,
        "separate structures",
      );
    });
    await test("host DOM mutation is detected before selection, and disposal leaves session ownership alone", async (view) => {
      const s = new ReadingSession(),
        snapshot = await readFlowDocument(s);
      view.render(snapshot);
      const match = snapshot.find("text").matches[0];
      root.querySelector("p").firstChild.data = "changed";
      throws(() => view.selectMatch(match), "READING_DOM_CHANGED");
      view.dispose();
      view.dispose();
      assert(!s.disposed && root.childNodes.length === 0, "view-only disposal");
      throws(() => view.render(snapshot), "VIEW_DISPOSED");
    });
    await test("failed admission cannot replace a successful native reading surface", async (view) => {
      view.render(
        await readFlowDocument(new ReadingSession([node("heading", "Retained", { level: 1 })])),
      );
      const before = root.firstChild;
      try {
        view.render(await readFlowDocument(new ReadingSession([node("script", "bad")])));
        throw new Error("admitted bad role");
      } catch (error) {
        assert(error.code === "INVALID_READING_DATA", "expected admission error");
      }
      assert(root.firstChild === before, "unchanged DOM");
    });
    return results;
  } finally {
    root.remove();
  }
}
