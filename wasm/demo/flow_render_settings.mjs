// Applied renderer configuration, not CSS pretending to change engine metrics.
// Applied data-only primitives: never source, file handles, images or trust grants.

import { normalizeFlowExport } from "../flow_export.mjs";
import { FLOW_SOURCE_LIMIT, FlowError, validateCreation } from "../flow_session.mjs";
import { normalizeAppearance, normalizeFontEmbedding, normalizeHtmlFontFormat } from "../render_typography.mjs";

const DEFAULTS = Object.freeze({
  profile: null,
  smartPunctuation: false,
  appearance: null,
  fontEmbedding: null,
  htmlFontFormat: null,
  font: "sans",
  bodySize: 14,
  codeSize: 13,
  lineHeight: 20,
  title: "",
  lang: "",
  toc: null,
  tocDepth: null,
  svgWidthPt: null,
  author: "",
  pdfPolicy: "off",
  pageNumbers: true,
  codeLineNumbers: null,
  baseFontSize: null,
  headingScale: null,
  tableFontSize: null,
  fitToPages: null,
  headerLeft: "",
  headerCenter: "",
  headerRight: "",
  footerLeft: "",
  footerCenter: "",
  footerRight: "",
  headerRule: null,
  footerRule: null,
  skipFirstPage: null,
  pageSize: null,
  pageOrientation: null,
  pageWidthPt: null,
  pageHeightPt: null,
  marginTopPt: null,
  marginRightPt: null,
  marginBottomPt: null,
  marginLeftPt: null,
  baselineGridPt: null,
  optimalPagination: null,
  strictPagination: null,
  footnoteBacklinks: null,
  splitFootnotes: null,
  typographyHomogeneous: null,
  typographyAntiriver: null,
  typographyPareto: null,
  typographyThemeSpacing: null,
  pdfLineHeight: null,
  tableCellPaddingXEm: null,
  tableCellPaddingYEm: null,
  microtype: null,
  darkMode: "auto",
  htmlCss: "",
  epubCss: "",
});
const PRESETS = Object.freeze({
  standard: Object.freeze({ font: "sans", bodySize: 14, codeSize: 13, lineHeight: 20 }),
  reading: Object.freeze({ font: "serif", bodySize: 18, codeSize: 15, lineHeight: 27 }),
  compact: Object.freeze({ font: "sans", bodySize: 12, codeSize: 11, lineHeight: 17 }),
});
const fail = (message) => {
  throw new FlowError("INVALID_OPTIONS", message);
};
const common = ["title", "lang", "toc", "tocDepth", "appearance"];
const pdfOnly = [
  "author",
  "pageNumbers",
  "codeLineNumbers",
  "baseFontSize",
  "headingScale",
  "tableFontSize",
  "fitToPages",
  "baselineGridPt",
  "optimalPagination",
  "strictPagination",
  "footnoteBacklinks",
  "splitFootnotes",
  "microtype",
];
const PAGE_SIDES = Object.freeze({
  marginTopPt: "topPt",
  marginRightPt: "rightPt",
  marginBottomPt: "bottomPt",
  marginLeftPt: "leftPt",
});
const TYPOGRAPHY_FIELDS = Object.freeze({
  typographyHomogeneous: "homogeneous",
  typographyAntiriver: "antiriver",
  typographyPareto: "pareto",
  typographyThemeSpacing: "themeSpacing",
});
const TYPOGRAPHY_SPACING = Object.freeze({
  pdfLineHeight: "lineHeight",
  tableCellPaddingXEm: "tableCellPaddingXEm",
  tableCellPaddingYEm: "tableCellPaddingYEm",
});
const RUNNING_TEXT = Object.freeze({
  header: Object.freeze({ headerLeft: "left", headerCenter: "center", headerRight: "right" }),
  footer: Object.freeze({ footerLeft: "left", footerCenter: "center", footerRight: "right" }),
});
const optionalSelects = ["profile", "appearance", "fontEmbedding", "htmlFontFormat", "microtype", "pageSize", "pageOrientation"];
const equal = (a, b) => Object.keys(DEFAULTS).every((key) => a.values[key] === b.values[key]);
const previewEqual = (a, b) =>
  Object.keys(a.preview).length === Object.keys(b.preview).length &&
  Object.keys(a.preview).every((key) => a.preview[key] === b.preview[key]);

export function normalizeRenderSettings(input = {}) {
  if (
    !input ||
    typeof input !== "object" ||
    Array.isArray(input) ||
    Object.keys(input).some((key) => !Object.hasOwn(DEFAULTS, key))
  )
    fail("Unsupported rendering settings.");
  for (const key of ["profile", "smartPunctuation", "appearance", "fontEmbedding", "htmlFontFormat", "htmlCss", "epubCss"]) {
    const field = Object.getOwnPropertyDescriptor(input, key);
    if ((field && !Object.hasOwn(field, "value")) || (!field && key in input))
      fail(`${key} must be a data-valued setting.`);
  }
  const values = Object.fromEntries(
    Object.entries(DEFAULTS).map(([key, value]) => [
      key,
      input[key] === undefined ? value : input[key],
    ]),
  );
  try {
    if (values.appearance !== null) values.appearance = normalizeAppearance(values.appearance);
    if (values.fontEmbedding !== null) values.fontEmbedding = normalizeFontEmbedding(values.fontEmbedding);
    if (values.htmlFontFormat !== null) values.htmlFontFormat = normalizeHtmlFontFormat(values.htmlFontFormat);
  } catch (error) { fail(error.message); }
  if (typeof values.smartPunctuation !== "boolean") fail("smartPunctuation must be boolean.");
  const { font, layout, profile, smartPunctuation } = validateCreation("", {
    font: values.font,
    profile: values.profile === null ? undefined : values.profile,
    ...(values.smartPunctuation ? { smartPunctuation: true } : {}),
    bodySize: values.bodySize,
    codeSize: values.codeSize,
    lineHeight: values.lineHeight,
  });
  for (const [key, min, max] of [
    ["bodySize", 8, 48],
    ["codeSize", 6, 40],
    ["lineHeight", 8, 72],
  ]) {
    if (layout[key] < min || layout[key] > max) fail(`${key} must be from ${min} to ${max}.`);
    values[key] = layout[key];
  }
  const preview = Object.freeze({
    font,
    ...(profile === undefined ? {} : { profile }),
    ...(smartPunctuation ? { smartPunctuation: true } : {}),
    bodySize: layout.bodySize,
    codeSize: layout.codeSize,
    lineHeight: layout.lineHeight,
  });
  for (const key of ["title", "lang", "author", "htmlCss", "epubCss", ...Object.values(RUNNING_TEXT).flatMap(Object.keys)])
    if (typeof values[key] !== "string")
      fail(`${key} must be text; use empty text for the renderer default.`);
  // Null is the explicit "renderer default" for optional switches/numbers. Do
  // not replace an omitted engine default with a guessed application default.
  for (const key of [
    "toc", "pageNumbers", "codeLineNumbers", "optimalPagination", "strictPagination",
    "footnoteBacklinks", "splitFootnotes",
    "headerRule", "footerRule", "skipFirstPage",
    ...Object.keys(TYPOGRAPHY_FIELDS),
  ]) {
    if (values[key] !== null && typeof values[key] !== "boolean")
      fail(`${key} must be boolean or null.`);
  }
  for (const key of [
    "tocDepth", "svgWidthPt", "baseFontSize", "headingScale", "tableFontSize", "fitToPages",
    "baselineGridPt", "pageWidthPt", "pageHeightPt", ...Object.keys(PAGE_SIDES),
    ...Object.keys(TYPOGRAPHY_SPACING),
  ]) {
    if (values[key] !== null && typeof values[key] !== "number")
      fail(`${key} must be numeric or null.`);
  }
  if (!["off", "2b", "2b-strict"].includes(values.pdfPolicy)) fail("Choose a supported PDF output policy.");
  if (![null, "disabled", "protrusion", "expansion"].includes(values.microtype)) fail("Invalid microtype.");
  if (!["auto", "disabled"].includes(values.darkMode)) fail("Invalid darkMode.");
  if (![null, "letter", "a4", "a5", "legal", "tabloid", "custom"].includes(values.pageSize))
    fail("Choose a supported PDF paper size.");
  if (![null, "portrait", "landscape"].includes(values.pageOrientation))
    fail("Choose portrait, landscape or the default PDF orientation.");
  // Keep the editable fields primitive for document reset and remount. The
  // export normalizer below owns geometry and validates the native f32 bounds.
  const page = {};
  if (values.pageSize === "custom") {
    if (values.pageWidthPt === null || values.pageHeightPt === null)
      fail("Custom PDF paper requires both width and height in points.");
    page.size = { widthPt: values.pageWidthPt, heightPt: values.pageHeightPt };
  } else {
    if (values.pageWidthPt !== null || values.pageHeightPt !== null)
      fail("Choose Custom PDF paper to use width and height, or clear those fields.");
    if (values.pageSize !== null) page.size = values.pageSize;
  }
  if (values.pageOrientation !== null) page.orientation = values.pageOrientation;
  const margins = Object.fromEntries(Object.entries(PAGE_SIDES)
    .filter(([key]) => values[key] !== null).map(([key, side]) => [side, values[key]]));
  if (Object.keys(margins).length) page.margins = margins;
  const typography = Object.fromEntries(Object.entries({ ...TYPOGRAPHY_FIELDS, ...TYPOGRAPHY_SPACING })
    .filter(([key]) => values[key] !== null).map(([key, mode]) => [mode, values[key]]));
  // Templates are literal data. The shared PDF normalizer owns their Unicode
  // and byte bounds; the renderer owns expansion, page-number sugar and fitting.
  const running = {};
  for (const [band, slots] of Object.entries(RUNNING_TEXT)) {
    const content = Object.fromEntries(Object.entries(slots)
      .filter(([key]) => values[key] !== "").map(([key, slot]) => [slot, values[key]]));
    if (values[`${band}Rule`] !== null) content.rule = values[`${band}Rule`];
    if (Object.keys(content).length) running[band] = content;
  }
  if (values.skipFirstPage !== null) running.skipFirstPage = values.skipFirstPage;
  const selected = (keys) =>
    Object.fromEntries(
      keys
        .filter((key) => values[key] !== null && values[key] !== "")
        .map((key) => [key, values[key]]),
    );
  // Validation only: real revision tokens are supplied by export admission.
  const validationToken = { revision: "0", layoutRevision: "0" };
  const [, html] = normalizeFlowExport(
    "html",
    { ...selected([...common, "author", "fontEmbedding", "htmlFontFormat"]), darkMode: values.darkMode,
      ...(values.htmlCss === "" ? {} : { customCss: values.htmlCss }) },
    validationToken,
  );
  const [, pdf] = normalizeFlowExport(
    "pdf",
    {
      ...selected([...common, ...pdfOnly]), metadataEpochSeconds: 0,
      ...(values.pdfPolicy === "off" ? {} : { pdfA: "2b", pdfAStrict: values.pdfPolicy === "2b-strict" }),
      ...(Object.keys(page).length ? { page } : {}),
      ...(Object.keys(typography).length ? { typography } : {}),
      ...(Object.keys(running).length ? { running } : {}),
    },
    validationToken,
  );
  const [, epub] = normalizeFlowExport(
    "epub", { ...selected([...common, "author", "fontEmbedding"]), darkMode: values.darkMode,
      ...(values.epubCss === "" ? {} : { customCss: values.epubCss }) }, validationToken,
  );
  const [, svg] = normalizeFlowExport(
    "svg",
    {
      ...selected(["toc", "tocDepth", "appearance"]),
      ...(values.svgWidthPt === null ? {} : { maxWidthPt: values.svgWidthPt }),
    },
    validationToken,
  );
  return Object.freeze({ values: Object.freeze(values), preview, html, pdf, epub, svg });
}

// The layout verifier uses its own report budget and accepts only layout options.
export function pdfLayoutVerificationOptions({ pdfA, pdfAStrict, maxOutputBytes, ...layout }) {
  return layout;
}

const booleanChoices = [
  ["", "Renderer default"],
  ["true", "On"],
  ["false", "Off"],
];
const FIELDS = [
  [
    "profile",
    "Markdown dialect (preview and exports)",
    "select",
    [
      ["", "Renderer default (GFM plus)"],
      ["commonmark-gfm", "CommonMark + GFM"],
      ["gfm-plus", "GFM plus"],
    ],
  ],
  [
    "font",
    "Bundled font (preview and exports)",
    "select",
    [
      ["sans", "Sans"],
      ["serif", "Serif"],
    ],
  ],
  ["smartPunctuation", "Smart punctuation (preview and exports)", "checkbox"],
  ["bodySize", "Canvas body size", "number", 8, 48],
  ["codeSize", "Canvas code size", "number", 6, 40],
  ["lineHeight", "Canvas line height", "number", 8, 72],
  ["appearance", "Publication appearance (all exports)", "select", [
    ["", "Renderer default"],
    ["auto", "Automatic"],
    ["light", "Light"],
    ["dark", "Dark"],
    ["charcoal", "Charcoal"],
    ["high-contrast-light", "High contrast light"],
    ["high-contrast-dark", "High contrast dark"],
  ]],
  ["title", "Export title (empty uses renderer default)", "textarea", 4096],
  ["lang", "Export language tag (for example, de-DE)", "text", 64],
  ["toc", "Export table of contents", "boolean", booleanChoices],
  ["tocDepth", "Contents depth (empty uses renderer default)", "number", 1, 6, true],
  ["svgWidthPt", "SVG poster width in points (optional, default 612)", "number", 144, 14400],
  ["author", "HTML/PDF/EPUB author (empty uses source metadata)", "textarea", 4096],
  ["pdfPolicy", "PDF output policy", "select", [
    ["off", "Standard PDF"], ["2b", "PDF/A-2b archival"], ["2b-strict", "PDF/A-2b archival, strict"],
  ]],
  ["pageNumbers", "PDF page numbers", "boolean", booleanChoices],
  ["codeLineNumbers", "PDF code line numbers", "boolean", booleanChoices],
  ["baseFontSize", "PDF body size in points (optional)", "number", 6, 24],
  ["headingScale", "PDF heading scale (optional)", "number", 1.05, 2],
  ["tableFontSize", "PDF table size in points (optional)", "number", 5, 24],
  ["fitToPages", "PDF target page count (optional, not guaranteed)", "number", 1, 1000, true],
  ["headerLeft", "PDF header left", "textarea", 4096],
  ["headerCenter", "PDF header center", "textarea", 4096],
  ["headerRight", "PDF header right", "textarea", 4096],
  ["headerRule", "PDF header rule", "boolean", booleanChoices],
  ["footerLeft", "PDF footer left", "textarea", 4096],
  ["footerCenter", "PDF footer center (overrides automatic page number)", "textarea", 4096],
  ["footerRight", "PDF footer right", "textarea", 4096],
  ["footerRule", "PDF footer rule", "boolean", booleanChoices],
  ["skipFirstPage", "Leave the first PDF page without headers, footers or page numbers", "boolean", booleanChoices],
  ["pageSize", "PDF paper size", "select", [
    ["", "Renderer default"], ["letter", "Letter"], ["a4", "A4"], ["a5", "A5"],
    ["legal", "Legal"], ["tabloid", "Tabloid"], ["custom", "Custom dimensions"],
  ]],
  ["pageOrientation", "PDF orientation", "select", [
    ["", "Default / preserve custom dimensions"], ["portrait", "Portrait"], ["landscape", "Landscape"],
  ]],
  ["pageWidthPt", "Custom paper width (points, 72 per inch)", "number", 144, 14400],
  ["pageHeightPt", "Custom paper height (points, 72 per inch)", "number", 144, 14400],
  ["marginTopPt", "PDF top margin (points, default 72)", "number", 0, 14400],
  ["marginRightPt", "PDF right margin (points, default 72)", "number", 0, 14400],
  ["marginBottomPt", "PDF bottom margin (points, default 72)", "number", 0, 14400],
  ["marginLeftPt", "PDF left margin (points, default 72)", "number", 0, 14400],
  ["baselineGridPt", "PDF baseline grid (points, 0 disables; 1–144 enables)", "number", 0, 144],
  ["optimalPagination", "PDF optimal pagination", "boolean", booleanChoices],
  ["strictPagination", "Require exact PDF pagination (refuse fallback)", "boolean", booleanChoices],
  ["footnoteBacklinks", "PDF note numbers link back to their citations", "boolean", booleanChoices],
  ["splitFootnotes", "Continue long PDF footnotes across page feet", "boolean", booleanChoices],
  ["typographyHomogeneous", "PDF homogeneous paragraph spacing", "boolean", booleanChoices],
  ["typographyAntiriver", "PDF reduce spacing rivers", "boolean", booleanChoices],
  ["typographyPareto", "PDF paragraph alternatives", "boolean", booleanChoices],
  ["typographyThemeSpacing", "Use theme spacing in PDF", "boolean", booleanChoices],
  ["pdfLineHeight", "PDF body line height (1–4 times the font size)", "number", 1, 4],
  ["tableCellPaddingXEm", "PDF horizontal table padding (0–8 em)", "number", 0, 8],
  ["tableCellPaddingYEm", "PDF vertical table padding (0–8 em)", "number", 0, 8],
  [
    "microtype",
    "PDF microtypography",
    "select",
    [
      ["", "Renderer default"],
      ["disabled", "Disabled"],
      ["protrusion", "Protrusion"],
      ["expansion", "Expansion"],
    ],
  ],
  [
    "darkMode",
    "Automatic HTML and EPUB light/dark behavior",
    "select",
    [
      ["auto", "Follow reader's light/dark preference"],
      ["disabled", "Use light in automatic mode"],
    ],
  ],
  ["fontEmbedding", "Fonts embedded in HTML and EPUB", "select", [
    ["", "Renderer default"], ["subset", "Subset for this document"],
    ["full", "Full fonts (preserve shaping tables, larger files)"],
  ]],
  ["htmlFontFormat", "Embedded HTML font format", "select", [
    ["", "Renderer default"], ["woff1", "WOFF1"], ["woff2", "WOFF2"], ["ttf", "TTF"],
  ]],
  ["htmlCss", "HTML replacement stylesheet (blank keeps the theme)", "textarea", FLOW_SOURCE_LIMIT],
  ["epubCss", "EPUB replacement stylesheet (blank keeps the theme)", "textarea", FLOW_SOURCE_LIMIT],
];
function mount(root) {
  let panel = root.querySelector("#render-settings");
  if (!panel) {
    const make = (tag, text, id) => {
      const node = root.createElement(tag);
      if (tag === "button") node.style.minHeight = "44px";
      if (text !== undefined) node.textContent = text;
      if (id) node.id = id;
      return node;
    };
    panel = make("section", undefined, "render-settings");
    panel.setAttribute("aria-labelledby", "render-settings-title");
    const title = make("h2", "Typography and publishing", "render-settings-title");
    const help = make(
      "p",
      "Apply changes to use the selected Markdown dialect and measured typography. The dialect, bundled font and smart punctuation apply to the preview, all four exports and PDF verification. Smart punctuation renders typographic quotes, dashes and ellipses while retaining the original Markdown. Publication appearance applies to HTML, PDF, EPUB, SVG and PDF verification; Canvas keeps its preview palette. Canvas sizes affect only the flowing preview; PDF sizes use points and its separate page layout. Settings do not modify or save Markdown, and do not enable raw HTML or network images.",
      "render-settings-help",
    );
    panel.append(title, help);
    const form = make("form", undefined, "render-settings-form");
    // Application validation preserves all draft field values and explains
    // cross-field constraints; it does not rely on browser number clamping.
    form.noValidate = true;
    let group;
    for (const [key, label, type, first, max, integer] of FIELDS) {
      const groupTitle =
        key === "profile"
          ? "Authoring and measured preview"
          : key === "appearance"
            ? "Shared export options"
            : key === "author"
              ? "PDF publishing"
              : key === "headerLeft"
                ? "PDF headers and footers"
                : key === "pageSize"
                  ? "PDF paper and margins"
                  : key === "baselineGridPt"
                    ? "PDF pagination and typography"
                    : key === "darkMode"
                      ? "HTML and EPUB publishing"
                      : null;
      if (groupTitle) {
        group = make("fieldset");
        group.append(make("legend", groupTitle));
        if (key === "headerLeft") group.append(make(
          "p",
          "Text supports {page}, {pages}, {title}, {author}, {date}, {section} and {chapter}; unknown tokens remain literal. Empty slots are omitted. A nonempty footer center takes precedence over automatic page numbers and remains visible when page numbers are Off. Skipping the first page requires a nonempty header/footer or an enabled rule; for page numbers alone, enter {page} in Footer center. Page numbering still counts the first page. Headers and footers must fit the selected margins and appear in the PDF. The flowing Canvas preview does not show them.",
          "render-running-help",
        ));
        form.append(group);
      }
      const row = make("p"),
        caption = make("label", label),
        id = `render-${key}`;
      caption.setAttribute("for", id);
      const field = make(
        type === "select" || type === "boolean" ? "select" : type === "textarea" ? "textarea" : "input",
        undefined,
        id,
      );
      field.setAttribute("aria-describedby", "render-settings-help render-settings-status"
        + (Object.values(RUNNING_TEXT).some(slots => Object.hasOwn(slots, key))
          || ["headerRule", "footerRule", "skipFirstPage"].includes(key) ? " render-running-help" : ""));
      field.style.maxWidth = "100%";
      field.style.minHeight = "44px";
      if (field.tagName.toLowerCase() === "select") {
        for (const [value, text] of first) {
          const option = make("option", text);
          option.value = value;
          field.append(option);
        }
      } else {
        if (type === "textarea") { field.rows = 2; field.style.width = "100%"; }
        else field.type = type;
        field.autocomplete = "off";
        if (type === "number") {
          field.min = String(first);
          field.max = String(max);
          field.step = integer ? "1" : "any";
        } else if (type !== "checkbox") {
          field.maxLength = first;
          field.spellcheck = false;
        }
      }
      row.append(caption, field);
      group.append(row);
    }
    const presets = make("p");
    for (const [key, text] of [
      ["standard", "Standard preview"],
      ["reading", "Reading preview"],
      ["compact", "Compact preview"],
    ]) {
      const button = make("button", text, `render-preset-${key}`);
      button.type = "button";
      presets.append(button);
    }
    form.append(
      presets,
      make(
        "p",
        "Presets change only the preview draft fields, including the shared font. Click Apply to use them. Blank optional fields preserve renderer defaults. Paper dimensions and margins use points (72 per inch); margins must leave at least 72 points of content on each axis. A target page count is a fit request, not a guarantee, and cannot be combined with a fixed baseline grid. Continued footnotes support standard, optimal and strict pagination, including baseline grids. Strict pagination reports an error when the engine cannot honor an exact plan. Explicit line height or table padding enables PDF theme spacing; leave that switch at default or turn it on.",
      ),
    );
    const actions = make("p");
    for (const [id, text] of [
      ["apply", "Apply settings"],
      ["discard", "Discard unapplied changes"],
      ["reset", "Reset all settings"],
    ]) {
      const button = make("button", text, `render-settings-${id}`);
      button.type = id === "apply" ? "submit" : "button";
      actions.append(button);
    }
    const status = make("p", "", "render-settings-status");
    status.setAttribute("role", "status");
    status.style.overflowWrap = "anywhere";
    form.append(actions, status);
    panel.append(form);
    const guide = make("a", "Typography and publishing details");
    guide.href = "../SETTINGS.md";
    panel.append(guide);
    const anchor = root.querySelector("#export-controls");
    if (!anchor?.parentNode) fail("The export controls mount is missing.");
    anchor.parentNode.insertBefore(panel, anchor);
  }
  const fields = Object.fromEntries(
    FIELDS.map(([key]) => [key, root.querySelector(`#render-${key}`)]),
  );
  const elements = Object.fromEntries(
    ["form", "apply", "discard", "reset", "status"].map((key) => [
      key,
      root.querySelector(`#render-settings-${key}`),
    ]),
  );
  const presets = Object.fromEntries(
    Object.keys(PRESETS).map((key) => [key, root.querySelector(`#render-preset-${key}`)]),
  );
  if (
    [...Object.values(fields), ...Object.values(elements), ...Object.values(presets)].some(
      (value) => !value,
    )
  )
    fail("Rendering settings markup is incomplete.");
  return { fields, ...elements, presets };
}

export function createRenderSettingsControls({
  root,
  sourceEditor,
  onApply,
  onInvalidate = () => {},
  initial,
  resetOnDocumentReplacement = true,
}) {
  if (typeof onApply !== "function" || typeof onInvalidate !== "function")
    fail("A synchronous rendering settings callback is required.");
  let applied = normalizeRenderSettings(initial),
    disposed = false,
    composing = false,
    finishingComposition = null,
    applying = false;
  const ui = mount(root),
    listeners = [],
    writtenViews = new Map();
  for (const field of Object.values(ui.fields)) field.disabled = false;
  const alive = () => {
    if (disposed)
      throw new FlowError("SESSION_DISPOSED", "Rendering settings controls are disposed.");
  };
  const write = (value) => {
    for (const [key, field] of Object.entries(ui.fields)) {
      if (field.type === "checkbox") {
        field.checked = value.values[key] === true;
        continue;
      }
      field.value = value.values[key] === null ? "" : String(value.values[key]);
      writtenViews.set(key, field.value);
    }
  };
  function draft() {
    const values = {};
    for (const [key, , type, , , integer] of FIELDS) {
      const text = ui.fields[key].value;
      if (type === "checkbox") {
        values[key] = ui.fields[key].checked === true;
      } else if (type === "number") {
        if (text === "" && DEFAULTS[key] === null) values[key] = null;
        else {
          if (!text.trim()) fail(`${key} is required.`);
          values[key] = Number(text);
          if (!Number.isFinite(values[key]) || (integer && !Number.isInteger(values[key])))
            fail(`Invalid ${key}.`);
        }
      } else if (type === "boolean") {
        if (!["", "true", "false"].includes(text)) fail(`Invalid ${key}.`);
        values[key] = text === "" ? null : text === "true";
      } else if (type === "textarea" && text === writtenViews.get(key)) {
        // Textarea views normalize CR/CRLF. Retain exact imported metadata
        // while its view is unchanged, including edits to unrelated controls.
        values[key] = applied.values[key];
      } else values[key] = optionalSelects.includes(key) && text === "" ? null : text;
    }
    return normalizeRenderSettings(values);
  }
  function pending() {
    try {
      return !equal(draft(), applied);
    } catch {
      return true;
    }
  }
  function refresh(message) {
    const dirty = pending();
    ui.apply.disabled = disposed || composing || !dirty;
    ui.discard.disabled = disposed || composing || !dirty;
    ui.reset.disabled = disposed || composing;
    for (const button of Object.values(ui.presets)) button.disabled = disposed || composing;
    if (!disposed)
      ui.status.textContent =
        message ??
        (dirty
          ? "Unapplied settings. Apply or discard them before preparing an export. Current Markdown is unchanged."
          : "Settings applied. The preview reports engine progress separately; no file has been saved. Dialect and publishing options reset when a different document is opened or restored.");
  }
  function commit(next) {
    alive();
    if (composing || applying)
      throw new FlowError(
        "SETTINGS_BUSY",
        "Finish text composition or the current settings operation first.",
      );
    if (equal(next, applied)) {
      write(applied);
      refresh();
      return false;
    }
    applying = true;
    try {
      // The host invalidates exports synchronously and submits the preview
      // intent using next.preview. No asynchronous renderer success is implied.
      onApply(next, Object.freeze({ previewChanged: !previewEqual(next, applied) }));
      applied = next;
      write(applied);
      refresh();
      return true;
    } finally {
      applying = false;
    }
  }
  const apply = () => commit(draft());
  const reset = () => commit(normalizeRenderSettings());
  const listen = (element, type, handler) => {
    element.addEventListener(type, handler);
    listeners.push(() => element.removeEventListener(type, handler));
  };
  const run = (action) => (event) => {
    if (disposed || event?.defaultPrevented) return;
    event?.preventDefault();
    try {
      action();
    } catch (error) {
      refresh(
        `${error instanceof FlowError ? `${error.code}: ${error.message}` : "Settings could not be applied."} Previous applied settings and source were retained.`,
      );
    }
  };
  listen(ui.form, "submit", run(apply));
  const changed = () => {
    onInvalidate();
    refresh();
  };
  listen(ui.form, "input", changed);
  listen(ui.form, "change", changed);
  listen(ui.form, "compositionstart", () => {
    if (finishingComposition !== null) clearTimeout(finishingComposition);
    finishingComposition = null;
    composing = true;
    onInvalidate();
    refresh();
  });
  listen(ui.form, "compositionend", () => {
    composing = false;
    if (finishingComposition !== null) clearTimeout(finishingComposition);
    // Publication remains fenced through a final input delivered after this
    // event; applying the settled draft keeps its existing synchronous API.
    const timer = setTimeout(() => {
      if (disposed || finishingComposition !== timer) return;
      finishingComposition = null;
    }, 0);
    finishingComposition = timer;
    refresh();
  });
  listen(
    ui.discard,
    "click",
    run(() => {
      write(applied);
      refresh();
    }),
  );
  listen(ui.reset, "click", run(reset));
  for (const [key, button] of Object.entries(ui.presets))
    listen(
      button,
      "click",
      run(() => {
        if (composing) return;
        for (const [name, value] of Object.entries(PRESETS[key]))
          ui.fields[name].value = String(value);
        onInvalidate();
        refresh(
          "Preview preset loaded as unapplied fields. Apply to use it; publishing fields were retained.",
        );
      }),
    );
  if (resetOnDocumentReplacement) listen(
    sourceEditor,
    "fmd-document-replaced",
    run(() => {
      // Plain Markdown carries no settings. Keep typography preferences, but
      // do not apply another document's grammar, author, title or language.
      composing = false;
      commit(normalizeRenderSettings({ ...applied.preview, profile: null, smartPunctuation: false }));
    }),
  );
  write(applied);
  refresh();
  return Object.freeze({
    get settings() {
      alive();
      return applied;
    },
    get dirty() {
      alive();
      return pending();
    },
    apply,
    reset,
    // Source-project recovery owns the document boundary, so it may replace an
    // old draft after validating the entire new source/settings capture.
    restore(input) {
      const next = normalizeRenderSettings(input);
      alive();
      composing = false;
      if (finishingComposition !== null) clearTimeout(finishingComposition);
      finishingComposition = null;
      return commit(next);
    },
    capture() {
      alive();
      if (composing || finishingComposition !== null || applying)
        throw new FlowError("SETTINGS_BUSY", "Finish text composition or the current settings operation first.");
      if (pending())
        throw new FlowError("UNAPPLIED_SETTINGS", "Apply or discard the settings fields before saving a project.");
      return applied.values;
    },
    exportOptions(format) {
      alive();
      if (!["html", "pdf", "epub", "svg"].includes(format))
        fail("Choose HTML, PDF, EPUB or SVG export.");
      if (composing || finishingComposition !== null || applying)
        throw new FlowError("SETTINGS_BUSY", "Finish text composition or the current settings operation first.");
      if (pending())
        throw new FlowError(
          "UNAPPLIED_SETTINGS",
          "Apply or discard the settings fields before exporting.",
        );
      return applied[format];
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      if (finishingComposition !== null) clearTimeout(finishingComposition);
      finishingComposition = null;
      for (const remove of listeners) remove();
      listeners.length = 0;
      for (const field of Object.values(ui.fields)) field.disabled = true;
      refresh();
      applied = normalizeRenderSettings();
    },
  });
}

// Source recovery owns these controls. The renderer subscribes to the same
// applied profile without becoming necessary for authoring or project saves.
const RENDER_SETTINGS_BINDINGS = new WeakMap();
export function getRenderSettingsBinding(sourceEditor) {
  let binding = RENDER_SETTINGS_BINDINGS.get(sourceEditor);
  if (binding) return binding;
  let owner = null, applied = normalizeRenderSettings(), revision = 0;
  const listeners = new Set();
  function notify(kind) {
    revision++;
    const event = Object.freeze({ kind, settings: applied, revision });
    for (const listener of listeners) {
      try { listener(event); } catch { /* A failed preview cannot block source recovery. */ }
    }
  }
  binding = Object.freeze({
    get settings() { return applied; },
    get revision() { return revision; },
    attach(controls) {
      if (owner) throw new FlowError("SETTINGS_BUSY", "Rendering settings already have an owner.");
      owner = controls; applied = controls.settings; notify("applied");
      return () => {
        if (owner === controls) { owner = null; notify("closed"); }
      };
    },
    publish(next) { applied = next; notify("applied"); },
    invalidate() { notify("draft"); },
    exportOptions(format) {
      if (!owner) throw new FlowError("SETTINGS_UNAVAILABLE", "Rendering settings are not ready.");
      return owner.exportOptions(format);
    },
    subscribe(listener) {
      if (typeof listener !== "function") throw new TypeError("A settings listener is required.");
      listeners.add(listener); return () => listeners.delete(listener);
    },
  });
  RENDER_SETTINGS_BINDINGS.set(sourceEditor, binding);
  return binding;
}
