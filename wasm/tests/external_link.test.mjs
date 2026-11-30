// Production destination admission and action ownership. The host opener is an
// explicit spy: these tests never contact a URL or launch an external application.
import assert from "node:assert/strict";
import test from "node:test";
import { createExternalLinkControls, externalLinkTarget } from "../demo/external_link.mjs";

class Element extends EventTarget {
  hidden = false; disabled = false; textContent = ""; isConnected = true;
}
function emit(element, type = "click", values = {}) {
  const event = new Event(type, { cancelable: true });
  Object.assign(event, values);
  element.dispatchEvent(event);
  return event;
}
function fixture() {
  const panel = new Element(), destination = new Element(), button = new Element();
  const opened = [], errors = [];
  let current = true, checks = 0;
  const controls = createExternalLinkControls({
    panel, destination, button, openWindow: (...args) => { opened.push(args); return null; },
    onError: error => errors.push(error),
  });
  const owner = () => {
    checks++;
    if (!current) throw Object.assign(new Error("stale preview"), { code: "STALE_SOURCE" });
  };
  return { panel, destination, button, opened, errors, controls, owner,
    revoke() { current = false; }, get checks() { return checks; } };
}

test("only complete absolute web, email and phone destinations are offered", () => {
  for (const [input, href, label] of [
    ["HTTPS://EXAMPLE.COM:443/a b?x=1&y=2#part", "https://example.com/a%20b?x=1&y=2#part", "Open website"],
    ["http://example.com", "http://example.com/", "Open website"],
    [" https://münich.example/é ", "https://xn--mnich-kva.example/%C3%A9", "Open website"],
    ["mailto:author@example.com?subject=Hello%20world", "mailto:author@example.com?subject=Hello%20world", "Open email app"],
    ["tel:+15551234567", "tel:+15551234567", "Open phone app"],
  ]) {
    assert.deepEqual(externalLinkTarget(input), { href, label });
    assert(Object.isFrozen(externalLinkTarget(input)));
  }
  for (const target of [null, 3, "", " ", "#part", "chapter.md#part", "../guide", "/guide",
    "//example.com", "https:example.com", "https://", "mailto:", "tel:",
    "javascript:alert(1)", "data:text/html,body", "file:///private", "blob:https://example.com/id",
    "ftp://example.com", "https%3a//example.com", "https&#58;//example.com",
    "https://example.com/\n", "\thttps://example.com", "https://example.com/\u007f",
    "https://example.com/\u0085", "https://example.com/\\evil", "https://example.com/%0a",
    "https://example.com/%255c", "https://example.com/%250d", "https://example.com/\ud800",
    "https://example.com/" + "a".repeat(4096)]) {
    assert.equal(externalLinkTarget(target), null, String(target));
  }
});

test("selection only shows canonical text; a separate explicit action uses safe window flags", () => {
  const f = fixture();
  assert.equal(f.panel.hidden, true);
  assert.equal(f.button.disabled, true);
  assert(f.controls.offer("https://EXAMPLE.com/a b", f.owner));
  assert.equal(f.panel.hidden, false);
  assert.equal(f.destination.textContent, "https://example.com/a%20b");
  assert.equal(f.button.textContent, "Open website");
  assert.equal(f.opened.length, 0);
  emit(f.button);
  assert.deepEqual(f.opened, [["https://example.com/a%20b", "_blank", "noopener,noreferrer"]]);
  assert.equal(f.errors.length, 0, "null is a valid noopener result");
  assert.equal(f.checks, 2, "owner is checked at selection and at activation");
  f.controls.dispose();
});

test("native button keyboard activation shares one click and ignores modified or repeated actions", () => {
  const f = fixture();
  f.controls.offer("mailto:author@example.com", f.owner);
  assert.equal(emit(f.button, "keydown", { key: "Enter" }).defaultPrevented, false);
  assert.equal(f.opened.length, 0, "keydown does not double-trigger the native click");
  emit(f.button, "click", { button: 0, detail: 0 });
  assert.equal(f.opened.length, 1);
  for (const values of [{ button: 1 }, { ctrlKey: true }, { metaKey: true },
    { altKey: true }, { shiftKey: true }, { detail: 2 }, { repeat: true }, { isComposing: true }])
    emit(f.button, "click", values);
  assert.equal(f.opened.length, 1);
  for (const values of [{ key: "Enter", repeat: true }, { key: " ", isComposing: true },
    { key: "Enter", ctrlKey: true }])
    assert.equal(emit(f.button, "keydown", values).defaultPrevented, true);
  f.controls.dispose();
});

test("unsubmitted changes, hidden/detached controls and changed displayed destinations cannot open", () => {
  for (const change of [
    f => f.revoke(), f => { f.panel.isConnected = false; },
    f => { f.button.isConnected = false; }, f => { f.destination.textContent = "different destination"; },
    f => { f.panel.hidden = true; }, f => { f.button.disabled = true; },
  ]) {
    const f = fixture();
    f.controls.offer("https://example.com/current", f.owner);
    change(f);
    emit(f.button);
    assert.equal(f.opened.length, 0);
    f.controls.dispose();
  }
});

test("revocation, rejected replacement and disposal clear the previous authority", () => {
  const f = fixture();
  f.controls.offer("tel:+15551234567", f.owner);
  assert.equal(f.button.textContent, "Open phone app");
  f.controls.clear(); emit(f.button);
  assert.equal(f.panel.hidden, true); assert.equal(f.destination.textContent, "");
  f.controls.offer("https://example.com", f.owner);
  assert.equal(f.controls.offer("javascript:alert(1)", f.owner), false);
  emit(f.button);
  f.controls.offer("https://example.com", f.owner);
  f.controls.dispose(); emit(f.button);
  assert.equal(f.controls.offer("https://example.com", f.owner), false);
  assert.equal(f.opened.length, 0);
});

test("a reentrant owner cannot redirect an activation or overwrite a newly selected link", () => {
  const f = fixture();
  let reenter = false;
  f.controls.offer("https://example.com/old", () => {
    if (reenter) f.controls.offer("https://example.com/new", f.owner);
  });
  reenter = true;
  emit(f.button);
  assert.equal(f.opened.length, 0);
  assert.equal(f.destination.textContent, "https://example.com/new");
  emit(f.button);
  assert.deepEqual(f.opened, [["https://example.com/new", "_blank", "noopener,noreferrer"]]);
  assert.equal(f.errors.length, 0);
  assert.equal(f.controls.offer("https://example.com/outer", () => {
    f.controls.offer("https://example.com/inner", f.owner);
  }), false);
  assert.equal(f.destination.textContent, "https://example.com/inner");
  f.controls.dispose();
});

test("an opener failure remains an error without retry or another resource request", () => {
  const panel = new Element(), destination = new Element(), button = new Element(), errors = [];
  let opens = 0;
  const controls = createExternalLinkControls({ panel, destination, button,
    openWindow() { opens++; throw new Error("host refused"); }, onError: error => errors.push(error) });
  controls.offer("https://example.com", () => {});
  emit(button); emit(button);
  assert.equal(opens, 1); assert.equal(errors.length, 1);
  assert.equal(panel.hidden, true); assert.equal(button.disabled, true);
  controls.dispose();
});
