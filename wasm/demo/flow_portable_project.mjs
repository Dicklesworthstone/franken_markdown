// Portable Flow projects contain source/settings and already-authorized image
// bytes. Loading a file never follows a Markdown destination or restores handles.
import { FlowError } from "../flow_session.mjs";
import { captureFlowProject, serializeFlowProject } from "./flow_project.mjs";
import { snapshotLocalImageSources, validateStoredImageMetadata, createStoredImageSources } from "./local_image_sources.mjs";

export const FLOW_PORTABLE_PROJECT_LIMIT = 64 * 1024 * 1024;
export const FLOW_PORTABLE_PROJECT_FORMAT = "franken-markdown-portable-flow-project";
const prepared = new WeakMap();
const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const fail = (code, message) => { throw new FlowError(code, message); };
const invalid = message => fail("INVALID_PROJECT", message);
function record(value, keys, label) {
  if (!value || typeof value !== "object" || Array.isArray(value)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(value)))
    invalid(label + " must be a plain record.");
  for (const key of Reflect.ownKeys(value)) {
    const field = Object.getOwnPropertyDescriptor(value, key);
    if (typeof key !== "string" || !keys.includes(key) || !field || !Object.hasOwn(field, "value"))
      invalid(label + " contains an unsupported field or accessor.");
  }
  return value;
}
function control(options) {
  const signal = options.signal ?? new AbortController().signal;
  const check = options.check ?? (() => {});
  if (typeof signal?.throwIfAborted !== "function" || typeof check !== "function")
    fail("INVALID_OPTIONS", "Portable work requires an AbortSignal and a snapshot check.");
  const fence = () => { signal.throwIfAborted(); check(); };
  fence();
  return { signal, fence, async turn() { fence(); await new Promise(resolve => setTimeout(resolve, 0)); fence(); } };
}
function utf8Bytes(text) {
  let size = 0;
  for (const character of text) {
    const scalar = character.codePointAt(0);
    if (scalar >= 0xd800 && scalar <= 0xdfff) invalid("Portable metadata contains an unpaired surrogate.");
    size += scalar < 0x80 ? 1 : scalar < 0x800 ? 2 : scalar < 0x10000 ? 3 : 4;
  }
  return size;
}
function filename(document) {
  let stem = document.filename.replace(/\.(md|markdown)$/i, "") || "document";
  const suffix = ".fmdflow.bundle.json";
  while (utf8Bytes(stem + suffix) > 240) stem = Array.from(stem).slice(0, -1).join("");
  return stem + suffix;
}
function encodeChunk(bytes, start, end) {
  let result = "";
  for (let i = start; i < end; i += 3) {
    const a = bytes[i], b = i + 1 < end ? bytes[i + 1] : 0, c = i + 2 < end ? bytes[i + 2] : 0;
    result += alphabet[a >> 2] + alphabet[((a & 3) << 4) | (b >> 4)]
      + (i + 1 < end ? alphabet[((b & 15) << 2) | (c >> 6)] : "=")
      + (i + 2 < end ? alphabet[c & 63] : "=");
  }
  return result;
}

/** Copy all explicitly selected images, including unused selections. Each read
 * physically settles before another starts; cancellation cannot multiply I/O. */
export async function flowPortableProjectDownload(document, settings, grant, options = {}) {
  const job = control(options);
  const project = captureFlowProject(document, settings);
  const source = serializeFlowProject(project.document, project.settings);
  if (!grant || typeof grant.embedded !== "boolean")
    fail("INVALID_OPTIONS", "Capture an explicit image grant before preparing a portable project.");
  const embedded = grant.embedded, inventory = snapshotLocalImageSources(grant.sources);
  const parts = []; let size = 0;
  const append = (text, ascii = false) => {
    const length = ascii ? text.length : utf8Bytes(text);
    if (length > FLOW_PORTABLE_PROJECT_LIMIT - size)
      fail("BUDGET_EXCEEDED", "Portable Flow project exceeds the 64 MiB JSON limit.");
    size += length; parts.push(text);
  };
  append('{"format":' + JSON.stringify(FLOW_PORTABLE_PROJECT_FORMAT)
    + ',"schemaVersion":1,"project":');
  append(source.trimEnd());
  append(',"embeddedImages":' + JSON.stringify(embedded) + ',"images":{"kind":'
    + JSON.stringify(inventory.kind) + ',"rootName":' + JSON.stringify(inventory.rootName)
    + ',"documentPath":' + JSON.stringify(inventory.documentPath) + ',"files":[');
  for (let index = 0; index < inventory.files.length; index++) {
    job.fence();
    const entry = inventory.files[index];
    // Account for encoded expansion before reading even the first byte.
    const metadata = (index ? "," : "") + '{"path":' + JSON.stringify(entry.path)
      + ',"size":' + entry.size + ',"encoding":"base64","data":"';
    if (utf8Bytes(metadata) + 4 * Math.ceil(entry.size / 3) + 2 > FLOW_PORTABLE_PROJECT_LIMIT - size)
      fail("BUDGET_EXCEEDED", "Portable Flow images exceed the remaining JSON budget.");
    append(metadata);
    let bytes = await inventory.read(index, job.signal);
    job.fence();
    for (let offset = 0; offset < bytes.length; offset += 24576) {
      append(encodeChunk(bytes, offset, Math.min(offset + 24576, bytes.length)), true);
      if (offset % 98304 === 0) await job.turn();
    }
    bytes = null;
    append('"}', true);
  }
  append("]}}\n", true);
  job.fence();
  const blob = new Blob(parts, { type: "application/json;charset=utf-8", endings: "transparent" });
  job.fence();
  if (blob.size !== size) fail("INVALID_PROJECT", "Portable project byte accounting disagreed with its output.");
  return Object.freeze({ filename: filename(project.document), blob,
    imageCount: inventory.files.length, imageBytes: inventory.totalBytes, embeddedImages: embedded });
}

const sextet = code => code >= 65 && code <= 90 ? code - 65
  : code >= 97 && code <= 122 ? code - 71 : code >= 48 && code <= 57 ? code + 4
    : code === 43 ? 62 : code === 47 ? 63 : -1;
async function validateEncoded(entry, job) {
  if (entry.encoding !== "base64" || typeof entry.data !== "string"
      || entry.data.length !== 4 * Math.ceil(entry.size / 3))
    invalid("Stored image encoding or declared size is invalid.");
  const length = entry.data.length;
  const padding = entry.data.endsWith("==") ? 2 : entry.data.endsWith("=") ? 1 : 0;
  if (length / 4 * 3 - padding !== entry.size)
    invalid("Stored image padding disagrees with its declared size.");
  for (let offset = 0; offset < length - padding; offset++) {
    if (sextet(entry.data.charCodeAt(offset)) < 0) invalid("Stored image base64 is malformed.");
    if (offset && offset % 131072 === 0) await job.turn();
  }
  const tail = sextet(entry.data.charCodeAt(length - padding - 1));
  if (padding && (tail & (padding === 2 ? 15 : 3))) invalid("Stored image base64 padding is not canonical.");
  job.fence();
}
async function decode(entry, job) {
  const bytes = new Uint8Array(entry.size); let next = 0;
  for (let offset = 0; offset < entry.data.length; offset += 4) {
    const a = sextet(entry.data.charCodeAt(offset)), b = sextet(entry.data.charCodeAt(offset + 1));
    const c = sextet(entry.data.charCodeAt(offset + 2)), d = sextet(entry.data.charCodeAt(offset + 3));
    bytes[next++] = (a << 2) | (b >> 4);
    if (next < bytes.length) bytes[next++] = ((b & 15) << 4) | (c >> 2);
    if (next < bytes.length) bytes[next++] = ((c & 3) << 6) | d;
    if (offset && offset % 131072 === 0) await job.turn();
  }
  job.fence();
  return bytes;
}

/** Returns source/settings and a resource review, not an active image grant.
 * Decoded resources stay private until the host accepts its existing replace
 * confirmation and consumes this review once. */
export async function readPortableFlowProjectFile(file, options = {}) {
  const job = control(options);
  if (!file || Object.prototype.toString.call(file) !== "[object File]"
      || typeof file.arrayBuffer !== "function" || !Number.isSafeInteger(file.size)
      || file.size < 1 || file.size > FLOW_PORTABLE_PROJECT_LIMIT)
    fail("INVALID_FILE", "Choose a portable Flow project up to 64 MiB.");
  const size = file.size;
  let buffer;
  try { buffer = await file.arrayBuffer(); }
  catch (cause) { throw new FlowError("FILE_READ_FAILED", "The portable project could not be read.", { cause }); }
  job.fence();
  if (Object.prototype.toString.call(buffer) !== "[object ArrayBuffer]" || buffer.byteLength !== size)
    fail("INVALID_FILE", "Portable project bytes did not match the admitted file size.");
  let text, raw;
  try { text = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(buffer); }
  catch (cause) { throw new FlowError("INVALID_UNICODE", "The portable project is not valid UTF-8.", { cause }); }
  buffer = null;
  try { raw = JSON.parse(text.charCodeAt(0) === 0xfeff ? text.slice(1) : text); }
  catch { invalid("Choose a valid portable Flow JSON project."); }
  text = null;
  record(raw, ["format", "schemaVersion", "project", "embeddedImages", "images"], "Portable Flow project");
  if (raw.format !== FLOW_PORTABLE_PROJECT_FORMAT || raw.schemaVersion !== 1
      || typeof raw.embeddedImages !== "boolean") invalid("Unsupported portable Flow project format.");
  record(raw.project, ["schema", "version", "document", "settings"], "Portable source project");
  if (raw.project.schema !== "franken-markdown-flow-project" || raw.project.version !== 1)
    invalid("Unsupported portable source project version.");
  const project = captureFlowProject(raw.project.document, raw.project.settings);
  record(raw.images, ["kind", "rootName", "documentPath", "files"], "Portable image grant");
  if (!Array.isArray(raw.images.files) || raw.images.files.length > 128)
    invalid("Portable projects contain at most 128 selected images.");
  const records = raw.images.files.map(entry => record(entry, ["path", "size", "encoding", "data"], "Stored image"));
  const metadata = validateStoredImageMetadata({
    kind: raw.images.kind, rootName: raw.images.rootName, documentPath: raw.images.documentPath,
    files: records.map(({ path, size }) => ({ path, size })),
  });
  // Complete metadata, size and alphabet admission precedes every decoded buffer.
  for (const entry of records) await validateEncoded(entry, job);
  const payloads = [];
  try {
    for (const entry of records) payloads.push(await decode(entry, job));
    const sources = createStoredImageSources(metadata, payloads);
    job.fence();
    const resources = Object.freeze({ imageCount: records.length, imageBytes: metadata.totalBytes,
      paths: Object.freeze(metadata.files.map(entry => entry.path)), kind: metadata.kind,
      rootName: metadata.rootName, documentPath: metadata.documentPath, embeddedImages: raw.embeddedImages });
    const review = Object.freeze({ ...project, resources });
    prepared.set(review, Object.freeze({ sources, embedded: raw.embeddedImages }));
    return review;
  } finally { payloads.length = 0; }
}
export function consumePortableFlowProject(review, { authorizeImages = false } = {}) {
  if (authorizeImages !== true)
    fail("RESOURCE_AUTHORIZATION_REQUIRED", "Accept the portable project's source and images before restoring it.");
  const grant = prepared.get(review);
  if (!grant) fail("INVALID_PROJECT", "This portable project review has expired or was already consumed.");
  prepared.delete(review);
  return grant;
}
export function discardPortableFlowProject(review) { prepared.delete(review); }
