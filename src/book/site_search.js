/* Offline bootstrap. The shared engine is embedded immediately before it. */
(() => {
  const api = createBookSearchEngine();
  if (typeof module === "object" && module.exports) module.exports = api;
  else if (typeof document === "object") api.mount(document);
})();
