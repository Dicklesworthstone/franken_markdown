// Production semantic admission, reader and demo controls. Native reading pages
// and DOM primitives are explicit doubles; no URL is opened by this test host.
import assert from "node:assert/strict";
import test from "node:test";
import { readFlowDocument, FlowReadingError } from "../flow-reader.js";
import { createReadingControls } from "../demo/flow_reading_controls.mjs";
import { node, ReadingSession } from "./flow_reading_fixtures.mjs";

class Element extends EventTarget {
  constructor(tag, ownerDocument, nodeType = 1) {
    super(); Object.assign(this, { tagName: tag.toUpperCase(), ownerDocument, nodeType });
  }
  children = []; parentNode = null; attrs = new Map(); style = {};
  value = ""; checked = false; disabled = false; hidden = false; scrollTop = 0;
  get isConnected() { return this === this.ownerDocument.body || this.parentNode?.isConnected === true; }
  get textContent() { return this.nodeType === 3 ? this.data : this.children.map(c => c.textContent).join(""); }
  set textContent(text) { this.replaceChildren(this.ownerDocument.createTextNode(String(text))); }
  append(...nodes) {
    for (const child of nodes) {
      if (child.nodeType === 11) { this.append(...child.children); child.children = []; continue; }
      if (child.parentNode) child.parentNode.children.splice(child.parentNode.children.indexOf(child), 1);
      child.parentNode = this; this.children.push(child);
    }
  }
  replaceChildren(...nodes) {
    for (const child of this.children) child.parentNode = null;
    this.children = []; this.append(...nodes);
  }
  contains(node) { return this === node || this.children.some(child => child.contains(node)); }
  setAttribute(key, value) { this.attrs.set(key, value); }
  getAttribute(key) { return this.attrs.get(key) ?? null; }
  querySelector(selector) {
    const index = selector.match(/^\[data-flow-node="(\d+)"\]$/)?.[1];
    for (const child of this.children) {
      if (index !== undefined ? child.getAttribute("data-flow-node") === index
        : child.tagName === selector.toUpperCase()) return child;
      const found = child.querySelector(selector); if (found) return found;
    }
    return null;
  }
  getBoundingClientRect() { return { top: 0 }; }
  focus() { this.dispatchEvent(new Event("focus")); }
  setSelectionRange(start, end) { this.selectionStart = start; this.selectionEnd = end; }
}
function documentDouble() {
  const doc = {
    createElement(tag) { return new Element(tag, doc); },
    createDocumentFragment() { return new Element("fragment", doc, 11); },
    createTextNode(data) { return Object.assign(new Element("text", doc, 3), { data }); },
    createTreeWalker(root) {
      const nodes = [];
      const walk = node => { if (node.nodeType === 3) nodes.push(node); for (const child of node.children) walk(child); };
      walk(root); let index = 0;
      return { nextNode() { return nodes[index++] ?? null; } };
    },
  };
  doc.body = doc.createElement("body");
  return doc;
}
function emit(element, type = "click", values = {}) {
  const event = Object.assign(new Event(type, { cancelable: true }), { button: 0, ...values });
  element.dispatchEvent(event); return event;
}
async function fixture(t, { external = true, target = "https://example.com/reference" } = {}) {
  const doc = documentDouble(), make = tag => { const el = doc.createElement(tag); doc.body.append(el); return el; };
  const f = { root: make("article"), panel: make("details"), query: make("input"),
    insensitive: make("input"), wholeWord: make("input"), previous: make("button"), next: make("button"),
    outline: make("select"), sourceButton: make("button"), status: make("p"), sourceEditor: make("textarea"),
    externalPanel: make("p"), destination: make("bdi"), openButton: make("button"),
    source: "Original Markdown source", desired: null, state: "ready", navigated: [], opened: [] };
  f.sourceEditor.value = f.source;
  f.controls = createReadingControls({ ...f, getLocation(index, snapshot) {
    if (f.state !== "ready" || snapshot !== f.desired || f.sourceEditor.value !== f.source)
      throw new FlowReadingError("STALE_REVISION", "host preview does not match source");
    return { ...snapshot.locate(index), sourceRange: { start: 0, end: 8 } };
  }, onNavigate: location => f.navigated.push(location),
  externalLink: external ? { panel: f.externalPanel, destination: f.destination, button: f.openButton,
    openWindow: (...args) => { f.opened.push(args); return null; } } : undefined });
  f.ready = snapshot => { f.state = "ready"; f.desired = snapshot;
    f.controls.update({ status: "ready", document: snapshot }); };
  f.replace = async (nextTarget = target) => {
    const session = new ReadingSession([node("heading", "Start", { level: 1, anchorId: "start" }),
      node("paragraph", "Visit", { inlineRuns: [{ startByte: 0, endByte: 5,
        style: { bold: false, italic: false, code: false, strikethrough: false },
        link: { target: nextTarget, activeTarget: nextTarget } }] })]);
    const snapshot = await readFlowDocument(session); f.ready(snapshot);
    await f.controls.whenIdle(); return { session, snapshot };
  };
  f.initial = await f.replace();
  f.link = () => f.root.querySelector("a");
  t.after(() => f.controls.dispose());
  return f;
}

test("semantic links are inert unless the host opts into explicit external controls", async t => {
  const f = await fixture(t, { external: false });
  emit(f.link());
  assert.equal(f.link().getAttribute("href"), null);
  assert.match(f.status.textContent, /External links are not opened/);
  assert.deepEqual(f.opened, []); assert.deepEqual(f.navigated, []);
});
test("semantic links selected by keyboard display their exact destination before opening", async t => {
  for (const target of ["https://example.com/reference", "mailto:author@example.com", "tel:+15551234567"]) {
    const f = await fixture(t, { target });
    const event = emit(f.link(), "keydown", { key: "Enter" });
    assert.equal(event.defaultPrevented, true); assert.equal(f.link().getAttribute("href"), null);
    assert.equal(f.externalPanel.hidden, false); assert.equal(f.destination.textContent, target);
    assert.deepEqual(f.opened, []); assert.deepEqual(f.navigated, []);
    emit(f.openButton, "keydown", { key: " " }); assert.deepEqual(f.opened, []);
    emit(f.openButton, "click", { detail: 0 });
    assert.deepEqual(f.opened, [[target, "_blank", "noopener,noreferrer"]]);
    emit(f.sourceButton);
    assert.equal(f.sourceEditor.selectionStart, 0); assert.equal(f.sourceEditor.selectionEnd, 8);
    assert.equal(f.sourceEditor.value, f.source);
  }
});
test("semantic external action rejects unsent source, stale native state and retired controls", async t => {
  for (const revoke of [
    f => { f.sourceEditor.value += " unsent"; },
    f => f.initial.session.edit(),
    f => f.initial.session.reflow(),
    f => emit(f.sourceEditor, "input"),
    f => emit(f.sourceEditor, "fmd-document-replaced"),
    f => f.controls.update({ status: "busy" }),
    f => f.controls.update({ status: "disposed" }),
    f => f.controls.dispose(),
  ]) {
    const f = await fixture(t); emit(f.link());
    revoke(f); emit(f.openButton);
    assert.deepEqual(f.opened, []); assert.equal(f.externalPanel.hidden, true);
  }
});
test("semantic snapshot replacement revokes equal-revision links and their detached DOM listeners", async t => {
  const f = await fixture(t), old = f.link(); emit(old);
  await f.replace("https://example.com/new");
  assert.equal(f.externalPanel.hidden, true);
  emit(old); emit(f.openButton); assert.deepEqual(f.opened, []);
  emit(f.link()); emit(f.openButton);
  assert.deepEqual(f.opened, [["https://example.com/new", "_blank", "noopener,noreferrer"]]);
});
test("internal semantic navigation keeps its existing heading route and clears external actions", async t => {
  const f = await fixture(t); emit(f.link());
  await f.replace("#start"); emit(f.link());
  assert.equal(f.navigated.length, 1); assert.equal(f.navigated[0].nodeIndex, 0);
  assert.equal(f.externalPanel.hidden, true); emit(f.openButton); assert.deepEqual(f.opened, []);
  assert.equal(f.sourceEditor.value, f.source);
});
test("modified keys and modified reader text cannot manufacture an external selection", async t => {
  const f = await fixture(t), link = f.link();
  emit(link, "keydown", { key: "Enter", repeat: true });
  emit(link, "keydown", { key: "Enter", ctrlKey: true });
  emit(link, "click", { button: 1 });
  assert.equal(f.externalPanel.hidden, true);
  link.textContent = "Host changed the label"; emit(link);
  assert.equal(f.externalPanel.hidden, true); assert.deepEqual(f.opened, []);
});
