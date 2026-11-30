// Explicit demo navigation only. Merely selecting a renderer-supplied target
// never creates an href, resolves a relative URL, fetches data or opens a window.
const MAX_TARGET_UNITS = 4096;
const forbidden = /[\u0000-\u001f\u007f-\u009f\\]/u;
const whitespace = /^\p{White_Space}+|\p{White_Space}+$/gu;
const fail = (code, message) => { throw Object.assign(new Error(message), { code }); };

/** Return one absolute browser destination, without granting navigation.
 * Keep source spelling out of HTML attributes and show exactly the canonical
 * destination that the explicit action will open. Relative/file/data/script
 * targets remain owned by the host or by the existing internal-link resolver.
 */
export function externalLinkTarget(target) {
  if (typeof target !== "string" || !target.length || target.length > MAX_TARGET_UNITS
      || forbidden.test(target)) return null;
  for (const character of target) {
    const scalar = character.codePointAt(0);
    if (scalar >= 0xd800 && scalar <= 0xdfff) return null;
  }
  const value = target.replace(whitespace, "");
  const scheme = /^(https?):\/\/|^(mailto|tel):(?=.)/i.exec(value);
  if (!scheme) return null;
  // Match the renderer's conservative refusal of encoded ASCII controls and
  // backslashes, including nested percent escapes. Never rewrite the target
  // with these decoded probes, and never treat escaped UTF-8 bytes as C1 text.
  let probe = value, stable = false;
  for (let pass = 0; pass < 8; pass++) {
    if (forbidden.test(probe)) return null;
    const next = probe.replace(/%([0-7][0-9a-f])/gi,
      (_, byte) => String.fromCharCode(parseInt(byte, 16)));
    if (next === probe) { stable = true; break; }
    probe = next;
  }
  if (!stable) return null;
  let url;
  try { url = new URL(value); } catch { return null; }
  const protocol = (scheme[1] ?? scheme[2]).toLowerCase() + ":";
  if (url.protocol !== protocol || ((protocol === "http:" || protocol === "https:") && !url.hostname))
    return null;
  return Object.freeze({
    href: url.href,
    label: protocol === "mailto:" ? "Open email app"
      : protocol === "tel:" ? "Open phone app" : "Open website",
  });
}

/** Optional host-owned controls. Existing callers that omit them stay inert.
 * The host supplies its own window-opening function; invocation is synchronous
 * inside the separate native button's click, after checking the captured owner.
 * Native Enter/Space activation uses that same click path without a second
 * keyboard navigation handler. No global opener, location or fetch is used.
 */
export function createExternalLinkControls({
  panel, destination, button, openWindow, onError = () => {},
}) {
  if (!panel || !destination || !button || typeof openWindow !== "function"
      || typeof onError !== "function")
    throw new TypeError("External links require destination controls and an explicit host opener.");
  let disposed = false, choice = null, epoch = 0;
  function clear() {
    epoch++;
    choice = null;
    panel.hidden = true;
    button.disabled = true;
    destination.textContent = "";
    button.textContent = "Open external link";
  }
  function activate(event) {
    if (disposed || !choice || event.defaultPrevented || button.disabled || panel.hidden
        || (event.button !== undefined && event.button !== 0) || event.detail > 1
        || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey
        || event.isComposing || event.repeat) return;
    const selected = choice;
    try {
      if (panel.isConnected === false || button.isConnected === false
          || destination.textContent !== selected.target.href)
        fail("STALE_LINK", "The displayed link changed. Select the current link again.");
      selected.assertCurrent();
      if (disposed || choice !== selected || button.disabled || panel.hidden
          || destination.textContent !== selected.target.href)
        fail("STALE_LINK", "The selected link no longer belongs to this preview.");
      // noopener can legitimately return null on success; do not report a
      // blocked popup or promise that an external application actually opened.
      openWindow(selected.target.href, "_blank", "noopener,noreferrer");
    } catch (error) {
      // A reentrant host may already have selected another current link.
      if (disposed || choice !== selected) return;
      clear();
      onError(error);
    }
  }
  const key = event => {
    if ((event.key === "Enter" || event.key === " ") &&
        (event.repeat || event.isComposing || event.altKey || event.ctrlKey || event.metaKey))
      event.preventDefault();
  };
  button.addEventListener("click", activate);
  button.addEventListener("keydown", key);
  clear();
  return Object.freeze({
    offer(target, assertCurrent) {
      clear();
      if (disposed) return false;
      const ticket = epoch, admitted = externalLinkTarget(target);
      if (!admitted) return false;
      if (typeof assertCurrent !== "function")
        throw new TypeError("External navigation needs a current-preview check.");
      assertCurrent();
      if (disposed || ticket !== epoch) return false;
      choice = { target: admitted, assertCurrent };
      destination.textContent = admitted.href;
      button.textContent = admitted.label;
      button.disabled = false;
      panel.hidden = false;
      return true;
    },
    clear,
    dispose() {
      if (disposed) return;
      disposed = true;
      clear();
      button.removeEventListener("click", activate);
      button.removeEventListener("keydown", key);
    },
  });
}
