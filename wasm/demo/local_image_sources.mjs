import { FlowAssetError } from "../flow_raster.mjs";

const fail = (message) => {
  throw new FlowAssetError("INVALID_LOCAL_IMAGES", message);
};
const MAX_FILES = 128;
const MAX_FILE_BYTES = 8 * 1024 * 1024;
const MAX_TOTAL_BYTES = 32 * 1024 * 1024;
const MAX_DIRECTORY_ENTRIES = 4096;
const MAX_PATH_UNITS = 4096;
const MAX_DIRECTORY_PATH_UNITS = 1024 * 1024;
const MAX_URL_UNITS = 65536;
const MAX_REFERENCE_UNITS = 1024 * 1024;
// Native document assets use literal destination keys. Bound the additional
// aliases before reading bytes; together with the demo's source/CSS limits this
// fits its explicitly configured 64 MiB document-worker ingress budget.
const MAX_DOCUMENT_ASSET_BYTES = 48 * 1024 * 1024;
const MAX_DOCUMENT_KEY_UNITS = 512 * 1024;
const inventories = new WeakMap();
const encodedName = (name) => encodeURIComponent(name).replace(
  /[!'()*]/g,
  (ch) => `%${ch.charCodeAt(0).toString(16).toUpperCase()}`,
);
const reference = (name, destination) => `![${name.replace(/[\\[\]]/g, "\\$&")}](${destination})`;

function wellFormed(text) {
  for (let i = 0; i < text.length; i++) {
    const unit = text.charCodeAt(i);
    if (unit >= 0xd800 && unit <= 0xdbff) {
      const next = text.charCodeAt(++i);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return false;
    } else if (unit >= 0xdc00 && unit <= 0xdfff) return false;
  }
  return true;
}

function validName(name) {
  return typeof name === "string" && name.length > 0 && name.length <= 512 &&
    wellFormed(name) && !/[\\/:?#<>\u0000-\u001f\u007f]/.test(name) &&
    name !== "." && name !== "..";
}

function loader(lookup) {
  return async (request, { signal, maxBytes }) => {
    const file = lookup(request.url);
    if (!file) return null;
    if (!Number.isSafeInteger(maxBytes) || maxBytes < 1 || file.size > maxBytes)
      fail("Selected image exceeds this loader's byte limit");
    signal.throwIfAborted();
    const bytes = new Uint8Array(await file.arrayBuffer());
    signal.throwIfAborted();
    if (bytes.byteLength !== file.size || bytes.byteLength > maxBytes)
      fail("Selected image changed while reading");
    return bytes;
  };
}

/** Snapshot an explicit flat picker grant. No directory traversal, URL resolution,
 * percent decoding, credential inference, network fallback or mutable file map. */
export function createLocalImageSources(files) {
  const byName = new Map(), references = [], entries = [];
  let count = 0, total = 0;
  for (const file of files) {
    if (++count > MAX_FILES) fail("Select at most 128 images");
    if (!(file instanceof Blob) || !validName(file.name))
      fail("Select files with plain local names");
    if (!file.size || file.size > MAX_FILE_BYTES || (total += file.size) > MAX_TOTAL_BYTES)
      fail("Selected files exceed the 8 MiB per-file or 32 MiB total limit");
    const encoded = encodedName(file.name);
    for (const name of new Set([file.name, encoded])) {
      if (byName.has(name)) fail("Duplicate or ambiguously encoded local filenames");
      byName.set(name, file);
    }
    references.push(reference(file.name, encoded));
    entries.push({ file, name: file.name, destination: encoded, rawDestination: file.name });
  }
  const lookup = (url) => typeof url === "string"
    ? byName.get(url.startsWith("./") ? url.slice(2) : url) : undefined;
  const sources = Object.freeze({
    count,
    references: Object.freeze(references),
    load: loader(lookup),
  });
  inventories.set(sources, { entries, lookup });
  return sources;
}

function pathParts(path) {
  if (typeof path !== "string" || path.length > MAX_PATH_UNITS) return null;
  const parts = path.split("/");
  return parts.length <= 64 && parts.every(validName) ? parts : null;
}

/** Capture only PNG/JPEG/GIF/SVG File objects from one explicit directory selection.
 * documentPath is a literal, root-relative Markdown filename, NOT a URL.
 * Nothing is read until load(); nonimage files grant no readable authority.
 * The directory name is removed, not guessed from a request or browser URL. */
export function createDirectoryImageSources(files, { documentPath = "" } = {}) {
  return directoryImageSources(files, documentPath);
}

/** Rebase an existing directory grant using its captured File/Blob objects.
 * This neither reopens a picker nor reads an ambient path. */
export function rebaseDirectoryImageSources(sources, documentPath) {
  const inventory = inventories.get(sources);
  if (!inventory || !Object.hasOwn(sources, "rootName")) fail("Rebase an existing directory image grant");
  return directoryImageSources(inventory.entries.map(entry => entry.file), documentPath);
}

function directoryImageSources(files, documentPath) {
  let base = [];
  if (documentPath !== "") {
    const parts = pathParts(documentPath);
    if (!parts || !/\.(md|markdown|txt)$/i.test(parts.at(-1)))
      fail("Markdown path must be a plain relative .md, .markdown or .txt filename");
    base = parts.slice(0, -1);
  }
  const byPath = new Map(), seen = new Set(), entries = [];
  let root = null, count = 0, total = 0, pathUnits = 0, scanned = 0;
  for (const file of files) {
    if (++scanned > MAX_DIRECTORY_ENTRIES) fail("Select a folder with at most 4096 files");
    if (!(file instanceof Blob)) fail("Directory entries must be selected File objects");
    const path = file.webkitRelativePath;
    const parts = pathParts(path);
    if (!parts || parts.length < 2 || parts.at(-1) !== file.name)
      fail("Directory files need an intact picker-relative path");
    if ((pathUnits += path.length) > MAX_DIRECTORY_PATH_UNITS)
      fail("Directory path metadata exceeds the 1 MiB limit");
    if (root === null) root = parts[0];
    if (parts[0] !== root) fail("Select one folder, not files from different roots");
    const relative = parts.slice(1).join("/");
    if (seen.has(relative)) fail("Duplicate directory paths are not allowed");
    seen.add(relative);
    // Extensions restrict the grant, not the decoder. FlowImageAssets still
    // validates the actual container and pixel limits before allocating ink.
    if (!/\.(png|jpe?g|gif|svg)$/i.test(parts.at(-1))) continue;
    if (++count > MAX_FILES) fail("Select a folder with at most 128 images");
    if (!file.size || file.size > MAX_FILE_BYTES || (total += file.size) > MAX_TOTAL_BYTES)
      fail("Selected images exceed the 8 MiB per-file or 32 MiB total limit");
    byPath.set(relative, file);
    entries.push({ path: parts.slice(1), name: parts.at(-1), file });
  }
  // Stable insertion order independent of a platform's directory enumeration.
  entries.sort((a, b) => {
    const left = a.path.join("/"), right = b.path.join("/");
    return left < right ? -1 : left > right ? 1 : 0;
  });
  let referenceUnits = 0;
  const references = entries.map((entry) => {
    const { path, name } = entry;
    let shared = 0;
    while (shared < base.length && shared < path.length - 1 && base[shared] === path[shared]) shared++;
    const ascent = Array(base.length - shared).fill("..");
    const destination = [...ascent, ...path.slice(shared).map(encodedName)].join("/");
    entry.destination = destination;
    entry.rawDestination = [...ascent, ...path.slice(shared)].join("/");
    const markdown = reference(name, destination);
    if ((referenceUnits += markdown.length) > MAX_REFERENCE_UNITS)
      fail("Generated image references exceed the 1 MiB limit");
    return markdown;
  });
  const lookup = (url) => {
    if (typeof url !== "string" || !url.length || url.length > MAX_URL_UNITS ||
      !wellFormed(url) || /^[\/\\]/.test(url) || /[\\:?#\u0000-\u001f\u007f]/.test(url)) return null;
    const parts = url.split("/");
    if (parts.length > 128) return null;
    const resolved = [...base];
    for (const raw of parts) {
      if (raw === ".") continue;
      if (raw === "..") {
        if (!resolved.length) return null;
        resolved.pop();
        continue;
      }
      let name;
      try { name = decodeURIComponent(raw); } catch { return null; }
      // Decode exactly once. Encoded separators/dot segments, absolute paths,
      // schemes, queries and fragments never acquire authority from a grant.
      if (!validName(name)) return null;
      resolved.push(name);
    }
    return byPath.get(resolved.join("/"));
  };
  const sources = Object.freeze({
    count,
    rootName: root ?? "",
    documentPath,
    references: Object.freeze(references),
    load: loader(lookup),
  });
  inventories.set(sources, { entries, lookup });
  return sources;
}

function abortable(value, signal) {
  return new Promise((resolve, reject) => {
    const clear = () => signal.removeEventListener("abort", abort);
    const abort = () => { clear(); reject(signal.reason); };
    signal.addEventListener("abort", abort, { once: true });
    Promise.resolve(value).then(result => { clear(); resolve(result); }, error => { clear(); reject(error); });
    if (signal.aborted) abort();
  });
}

/** Capture a bounded document-renderer grant using the same local/folder path
 * policy as Flow, including SVG directory entries. No Markdown parsing,
 * image decoding or network loading occurs while capturing the grant.
 * Native HTML/PDF validate the actual bytes and sanitize SVG when rendering. */
export function captureDocumentImageFiles(files, { folder = false, documentPath = "" } = {}) {
  if (typeof folder !== "boolean") fail("Choose individual files or one folder");
  const sources = folder
    ? directoryImageSources(files, documentPath) : createLocalImageSources(files);
  const { entries, lookup } = inventories.get(sources);
  if (!entries.length) fail("Choose at least one PNG, JPEG, GIF or SVG image");
  if (entries.some(entry => !/\.(png|jpe?g|gif|svg)$/i.test(entry.name)))
    fail("Choose PNG, JPEG, GIF or SVG image files");
  const bindings = [], seen = new Map();
  let expandedBytes = 0, keyUnits = 0, totalBytes = 0;
  for (const entry of entries) {
    totalBytes += entry.file.size;
    const candidates = new Set([entry.destination, entry.rawDestination,
      `./${entry.destination}`, `./${entry.rawDestination}`]);
    for (const destination of candidates) {
      // In particular, a literal '%' filename must not take over the decoded
      // alias of a different selected file. The established lookup decides.
      if (destination.trim() !== destination || lookup(destination) !== entry.file) continue;
      if (seen.has(destination)) {
        if (seen.get(destination) !== entry.file) fail("Ambiguous image destination aliases");
        continue;
      }
      if (destination.length > 8192 || new TextEncoder().encode(destination).length > 8192)
        fail("An image destination exceeds the document renderer's 8 KiB key limit");
      if ((keyUnits += destination.length) > MAX_DOCUMENT_KEY_UNITS)
        fail("Image destination aliases exceed the document metadata limit");
      if ((expandedBytes += entry.file.size) > MAX_DOCUMENT_ASSET_BYTES)
        fail("Images and their destination aliases exceed the 48 MiB render limit; choose fewer images");
      seen.set(destination, entry.file);
      bindings.push({ destination, entry });
    }
  }
  return Object.freeze({
    count: sources.count,
    rootName: sources.rootName ?? "",
    documentPath: folder ? documentPath : "",
    references: sources.references,
    totalBytes,
    async read(signal = new AbortController().signal) {
      signal.throwIfAborted();
      const owned = new Map();
      for (const entry of entries) {
        const bytes = await abortable(sources.load({ url: entry.destination }, {
          signal, maxBytes: MAX_FILE_BYTES,
        }), signal);
        signal.throwIfAborted();
        if (!bytes) fail("An image no longer belongs to the captured selection");
        owned.set(entry, new Uint8Array(bytes));
      }
      return Object.freeze(bindings.map(({ destination, entry }) => Object.freeze({
        destination, bytes: owned.get(entry),
      })));
    },
  });
}

/** Optional demo controls. The host owns revoking pixels, native bytes and
 * prepared exports in onChange, and calls clear when switching documents. */
export function createDirectoryImageControls({ container, status, onChange }) {
  const document = container.ownerDocument;
  const panel = document.createElement("details");
  const summary = document.createElement("summary");
  summary.textContent = "Load nested images from a local folder";
  const folder = document.createElement("input");
  folder.type = "file";
  folder.id = "image-folder";
  folder.multiple = true;
  const supported = "webkitdirectory" in folder;
  if (supported) folder.webkitdirectory = true;
  const folderLabel = document.createElement("label");
  folderLabel.htmlFor = folder.id;
  folderLabel.textContent = "Choose the folder containing the Markdown and its images";
  const path = document.createElement("input");
  path.type = "text";
  path.id = "image-document-path";
  path.maxLength = MAX_PATH_UNITS;
  path.autocomplete = "off";
  path.spellcheck = false;
  path.placeholder = "docs/guide.md (leave blank for the folder root)";
  const pathLabel = document.createElement("label");
  pathLabel.htmlFor = path.id;
  pathLabel.textContent = "Markdown file path within that folder";
  const apply = document.createElement("button");
  apply.type = "button";
  apply.id = "apply-image-folder";
  apply.textContent = "Use this image folder";
  const help = document.createElement("p");
  help.id = "image-folder-help";
  help.textContent = supported
    ? "Choose a small document folder, not your home directory. Only its PNG/JPEG/GIF/SVG files are read, on demand; other file contents are ignored. At most 4096 entries and 128 images. The path is relative to the selected folder, without its name. Apply replaces image access, clears old pixels and prepared exports, and restarts preview; it does not open or edit Markdown. Nothing is uploaded."
    : "Folder selection is unavailable in this browser. Use the individual-image picker, or reopen a portable project to restore its images and adjust their Markdown path.";
  folder.setAttribute("aria-describedby", `${help.id} image-status`);
  path.setAttribute("aria-describedby", `${help.id} image-status`);
  panel.append(summary, folderLabel, folder, pathLabel, path, help, apply);
  container.append(panel);
  let disposed = false, suspended = false, retained = null;
  const enabled = () => {
    folder.disabled = disposed || suspended || !supported;
    path.disabled = disposed || suspended || (!supported && !retained);
    apply.disabled = path.disabled || (!folder.files?.length && !retained);
  };
  const clear = () => {
    retained = null;
    folder.value = "";
    path.value = "";
    enabled();
  };
  const restore = sources => {
    if (!inventories.has(sources)) fail("Restore an existing local image grant");
    clear();
    if (sources.count && Object.hasOwn(sources, "rootName")) {
      retained = sources;
      path.value = sources.documentPath;
    }
    enabled();
  };
  const selected = () => {
    if (disposed || suspended || !supported) {
      clear();
      return;
    }
    enabled();
    if (folder.files?.length)
      status.textContent = "Folder selection is pending. Set the Markdown path, then use this image folder to replace the current image grant.";
  };
  const activate = () => {
    if (disposed || suspended || (!folder.files?.length && !retained)) return;
    let next;
    try {
      next = supported && folder.files?.length
        ? createDirectoryImageSources(folder.files, { documentPath: path.value })
        : rebaseDirectoryImageSources(retained, path.value);
    } catch (error) {
      status.textContent = `${error.code ?? "IMAGE_ERROR"}: ${error.message}. The previous grant is unchanged.`;
      return;
    }
    try {
      onChange(next);
    } catch (error) {
      // A host may have revoked its old grant before failing to start its new
      // renderer. Do not claim that an arbitrary host side effect rolled back.
      status.textContent = `Could not activate the image folder: ${error.message}. Source is unchanged; revoke image access before retrying.`;
    }
  };
  folder.addEventListener("change", selected);
  apply.addEventListener("click", activate);
  enabled();
  return Object.freeze({
    clear, restore,
    suspend() { suspended = true; clear(); },
    resume() { if (!disposed) { suspended = false; clear(); } },
    dispose() {
      if (disposed) return;
      disposed = true;
      clear();
      folder.removeEventListener("change", selected);
      apply.removeEventListener("click", activate);
      panel.remove();
    },
  });
}

/** Snapshot only an existing explicit grant. File handles and picker objects
 * remain private; one exact owned payload is read at a time by its index. */
export function snapshotLocalImageSources(sources) {
  const inventory = inventories.get(sources);
  if (!inventory) fail("Capture an existing local image grant");
  const kind = sources.count && Object.hasOwn(sources, "rootName") ? "directory" : "files";
  const files = inventory.entries.map(entry => ({
    path: kind === "directory" ? entry.path.join("/") : entry.name, size: entry.file.size,
  }));
  const metadata = validateStoredImageMetadata({
    kind, rootName: kind === "directory" ? sources.rootName : "",
    documentPath: kind === "directory" ? sources.documentPath : "", files,
  });
  return Object.freeze({
    ...metadata,
    async read(index, signal = new AbortController().signal) {
      if (!Number.isSafeInteger(index) || index < 0 || index >= files.length)
        fail("Unknown captured image");
      signal.throwIfAborted();
      const buffer = await inventory.entries[index].file.arrayBuffer();
      signal.throwIfAborted();
      if (Object.prototype.toString.call(buffer) !== "[object ArrayBuffer]"
          || buffer.byteLength !== files[index].size)
        fail("Selected image changed while reading");
      return new Uint8Array(new Uint8Array(buffer));
    },
  });
}

function storedRecord(value, keys) {
  if (!value || typeof value !== "object" || Array.isArray(value)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(value)))
    fail("Invalid stored image metadata");
  for (const key of Reflect.ownKeys(value)) {
    const field = Object.getOwnPropertyDescriptor(value, key);
    if (typeof key !== "string" || !keys.includes(key) || !field || !Object.hasOwn(field, "value"))
      fail("Stored image metadata cannot contain unknown fields or accessors");
  }
  return value;
}

/** Admit all logical paths, collisions and sizes BEFORE decoding stored bytes.
 * This is the same flat/directory grant policy, never a filesystem operation. */
export function validateStoredImageMetadata(value) {
  storedRecord(value, ["kind", "rootName", "documentPath", "files"]);
  const { kind, rootName, documentPath, files } = value;
  if (!["files", "directory"].includes(kind) || !Array.isArray(files) || files.length > MAX_FILES)
    fail("Stored images require at most 128 files in one flat or directory grant");
  if (kind === "files" ? rootName !== "" || documentPath !== "" : !validName(rootName))
    fail("Invalid stored image root");
  if (kind === "directory" && documentPath !== ""
      && (!pathParts(documentPath) || !/\.(md|markdown|txt)$/i.test(documentPath)))
    fail("Invalid stored Markdown path");
  const seen = new Set(), owned = [];
  let totalBytes = 0, pathUnits = 0;
  for (let index = 0; index < files.length; index++) {
    const field = Object.getOwnPropertyDescriptor(files, String(index));
    if (!field || !Object.hasOwn(field, "value")) fail("Stored images require plain entries");
    const entry = storedRecord(field.value, ["path", "size"]);
    const parts = pathParts(entry.path);
    if (!parts || (kind === "files" && parts.length !== 1)
        || (kind === "directory" && (parts.length >= 64
          || !/\.(png|jpe?g|gif|svg)$/i.test(parts.at(-1))
          || (rootName.length + entry.path.length + 1) > MAX_PATH_UNITS)))
      fail("Stored images require contained logical paths");
    if (!Number.isSafeInteger(entry.size) || entry.size < 1 || entry.size > MAX_FILE_BYTES
        || (totalBytes += entry.size) > MAX_TOTAL_BYTES)
      fail("Stored images exceed the 8 MiB per-file or 32 MiB total limit");
    pathUnits += entry.path.length + (kind === "directory" ? rootName.length + 1 : 0);
    if (pathUnits > MAX_DIRECTORY_PATH_UNITS) fail("Stored image paths exceed the metadata limit");
    const aliases = kind === "files" ? new Set([entry.path, encodedName(entry.path)]) : [entry.path];
    for (const alias of aliases) {
      if (seen.has(alias)) fail("Duplicate or ambiguous stored image paths");
      seen.add(alias);
    }
    owned.push(Object.freeze({ path: entry.path, size: entry.size }));
  }
  return Object.freeze({ kind, rootName, documentPath, files: Object.freeze(owned), totalBytes });
}

/** Build a fresh grant from admitted owned bytes. Reconstruct ordinary immutable
 * Blobs; no original handle, ambient path, URL resolver or permission is restored. */
export function createStoredImageSources(metadata, payloads) {
  const value = validateStoredImageMetadata({
    kind: metadata.kind, rootName: metadata.rootName, documentPath: metadata.documentPath,
    files: metadata.files,
  });
  if (!Array.isArray(payloads) || payloads.length !== value.files.length)
    fail("Stored image payloads do not match their metadata");
  const views = value.files.map((entry, index) => {
    const field = Object.getOwnPropertyDescriptor(payloads, String(index));
    const bytes = field?.value;
    if (!field || !Object.hasOwn(field, "value") || !ArrayBuffer.isView(bytes)
        || Object.prototype.toString.call(bytes) !== "[object Uint8Array]"
        || Object.prototype.toString.call(bytes.buffer) !== "[object ArrayBuffer]"
        || bytes.byteLength !== entry.size)
      fail("Stored image payloads need exact non-shared byte views");
    try { return new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength); }
    catch { fail("Stored image payload is detached"); }
  });
  const files = value.files.map((entry, index) => {
    const file = new Blob([views[index]]);
    Object.defineProperty(file, "name", { value: entry.path.split("/").at(-1) });
    if (value.kind === "directory")
      Object.defineProperty(file, "webkitRelativePath", { value: value.rootName + "/" + entry.path });
    return file;
  });
  return value.kind === "directory"
    ? createDirectoryImageSources(files, { documentPath: value.documentPath }) : createLocalImageSources(files);
}
