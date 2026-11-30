import { createBookWorker, createBookPublicationWorker } from "../book-worker.js";
import { createBookCollection, normalizeBookProject, readBookProject, readBookSourceFile, serializeBookProject } from "./book_collection.mjs";
import { createBookControls } from "./book_controls.mjs";
import { createBookImageControls, createBookImagePanel } from "./book_image_controls.mjs";
import { createBookFontControls, createBookFontPanel } from "./book_font_controls.mjs";
import {
  createBookInspectionControls,
  createBookInspectionPanel,
  createBookLinkControls,
  createBookLinkPanel,
  createBookSourceDiagnosticsControls,
  createBookSourceDiagnosticsPanel,
} from "./book_inspection_controls.mjs";
import { createBookLibraryControls } from "./book_library_controls.mjs";
import { createBookPdfControls, createBookPdfPanel, createBookPublicationControls } from "./book_pdf_controls.mjs";
import { createBookPreviewControls } from "./book_preview_controls.mjs";
import { createBookSearchControls } from "./book_search_controls.mjs";
import { createBookReaderSearchControls } from "./book_reader_search_controls.mjs";
import { createBookSourceHistoryControls } from "./book_source_history.mjs";
import { createBookSourceFormattingControls } from "./book_source_formatting.mjs";
import { createBookSourceRenameControls } from "./book_source_rename.mjs";

import { createBookFileControls } from "./book_file_controls.mjs";
import { createBookDirectoryControls } from "./book_directory_controls.mjs";
import { createBookSourceFolderControls } from "./book_source_folder_controls.mjs";
import { createBookEditionControls } from "./book_edition_controls.mjs";

const collection = createBookCollection();
let library = null,
  preview = null,
  pdfProof = null,
  publicationControls = null,
  fontControls = null,
  imageControls = null,
  search = null,
  readerSearch = null,
  sourceHistory = null,
  sourceFormatting = null,
  sourceRename = null,
  projectFiles = null,
  sourceDirectory = null,
  sourceFolder = null,
  edition = null,
  inspection = null,
  links = null,
  parserDiagnostics = null;
let controls = createBookControls({
  root: document,
  worker: createBookWorker({ retainBook: true }),
  collection,
  confirm: (text) => window.confirm(text),
  onProjectReplaced: () => { projectFiles?.detach(); library?.detach(); sourceHistory?.reset(); },
});
// Install file ownership before other components receive the source host, so
// library/new-book recovery cannot retain an unrelated disk-write connection.
try {
  projectFiles = createBookFileControls({ root: document, controls, collection, window,
    projectCodec: { normalizeBookProject, readBookProject, serializeBookProject },
    onProjectOpened: () => { library?.detach(); sourceHistory?.reset(); },
  });
  controls = projectFiles.controls;
} catch {
  const status = document.querySelector("#book-file-status") ?? document.querySelector("#status");
  if (status) status.textContent =
    "Connected project files are unavailable. Source imports/downloads, local-library saves and portable backups remain available.";
}
// Folder ownership follows the collection's project epoch, including identical
// project replacements through file/library/portable routes. It owns no worker.
try {
  sourceDirectory = createBookDirectoryControls({ root: document, controls, collection, window,
    projectCodec: { normalizeBookProject, serializeBookProject },
  });
} catch {
  const status = document.querySelector("#book-directory-status") ?? document.querySelector("#status");
  if (status) status.textContent =
    "Direct source-folder saving is unavailable. Project files, source downloads and portable backups remain available.";
}
// Reopen external source edits with the manifest's roles, order and settings.
try {
  sourceFolder = createBookSourceFolderControls({ root: document, controls, collection,
    projectCodec: { normalizeBookProject, readBookProject, readBookSourceFile },
    confirm: text => window.confirm(text),
    onProjectOpened: () => { library?.detach(); sourceHistory?.reset(); },
  });
} catch {
  const status = document.querySelector("#book-source-folder-status") ?? document.querySelector("#status");
  if (status) status.textContent =
    "Editable source-folder reopening is unavailable. Source-project import and ordinary folder import remain available.";
}
// Source history owns no renderer and survives presentation/resource edits.
try {
  sourceHistory = createBookSourceHistoryControls({ root: document, controls, collection });
} catch {
  const status = document.querySelector("#book-history-status") ?? document.querySelector("#status");
  if (status) status.textContent =
    "Book-wide source history is unavailable. Source editing, replacement-specific undo, saves and publication remain available.";
}
// Formatting is an ordinary source edit; history and publication observe input.
try {
  sourceFormatting = createBookSourceFormattingControls({ root: document, controls, collection });
} catch {
  document.querySelector("#status").textContent =
    "Source formatting is unavailable. Ordinary source editing, history, saves and publication remain available.";
}
// Refactoring owns a disposable source-only worker. Applying its reviewed result
// uses the existing atomic source tree and book-wide undo, never a file move.
let renameWorker = null;
try {
  renameWorker = createBookWorker();
  sourceRename = createBookSourceRenameControls({ root: document, controls, collection, worker: renameWorker });
} catch {
  renameWorker?.dispose();
  const status = document.querySelector("#book-rename-status") ?? document.querySelector("#status");
  if (status) status.textContent = "Reference-preserving source renaming is unavailable. Ordinary source editing and saves remain available.";
}
// One edition owns a separate publisher; ordinary exports and proofs retain
// their existing clients. Creating the publisher does not start a worker.
let editionPublisher = null;
try {
  editionPublisher = createBookPublicationWorker();
  edition = createBookEditionControls({ root: document, controls, collection, publisher: editionPublisher });
} catch {
  editionPublisher?.dispose();
  const status = document.querySelector("#book-edition-status") ?? document.querySelector("#status");
  if (status) status.textContent =
    "Multi-format editions are unavailable. Individual PDF/EPUB/site exports, source editing and project saves remain available.";
}
// Data-only publishing authoring does not require a worker or generated WASM.
try {
  publicationControls = createBookPublicationControls({ root: document, controls, collection });
} catch {
  const status = document.querySelector("#book-publication-status");
  if (status) status.textContent =
    "Publishing-profile controls are unavailable. Applied settings, source editing and ordinary publication remain available.";
}
// Image-byte edits reuse the collection's source/resource ownership. They do
// not start or cancel any of the publisher's independently owned workers.
try {
  createBookImagePanel(document);
  imageControls = createBookImageControls({
    root: document, controls, collection, confirm: (text) => window.confirm(text),
  });
} catch {
  const status = document.querySelector("#book-image-status");
  if (status) status.textContent =
    "Image management is unavailable. Existing images, ordinary imports and publication remain available.";
}
try {
  library = createBookLibraryControls({ root: document, controls, collection, window });
} catch {
  document.querySelector("#library-status").textContent =
    "Local library is unavailable. Editing, publishing and source downloads remain available; download a source project to keep your work.";
}
let previewWorker = null;
try {
  previewWorker = createBookWorker({ maxOutputBytes: 64 * 1024 * 1024, retainPreview: true });
  preview = createBookPreviewControls({
    root: document,
    controls,
    collection,
    window,
    worker: previewWorker,
    onSearchRequest: () => {
      if (!readerSearch) throw new Error("Rendered-book search is unavailable. Use a matching renderer package.");
      readerSearch.focus();
    },
    externalLink: {
      panel: document.querySelector("#preview-external"),
      destination: document.querySelector("#preview-external-target"),
      button: document.querySelector("#preview-external-open"),
      openWindow: (...args) => window.open(...args),
    },
  });
} catch {
  previewWorker?.dispose();
  document.querySelector("#preview-status").textContent =
    "Preview is unavailable. Editing, local saves and publication exports remain available.";
}
// Search uses the native expanded text index without rendering any book pages.
// Its worker and query lifetime are independent of publication and preview.
let readerSearchWorker = null;
try {
  readerSearchWorker = createBookWorker({ maxOutputBytes: 32 * 1024 * 1024 });
  readerSearch = createBookReaderSearchControls({
    root: document, controls, collection, worker: readerSearchWorker,
    onNavigate: (...args) => {
      if (!preview) throw new Error("Book preview is unavailable. Use a matching renderer package.");
      return preview.openDestination(...args);
    },
  });
} catch {
  readerSearchWorker?.dispose();
  document.querySelector("#reader-search-status").textContent =
    "Rendered-book search is unavailable. Source search, editing and publication remain available.";
}
// Native PDF proofing has a dedicated client: cancelling it cannot retire
// publication, HTML-site preview, inspection or link checking.
let pdfWorker = null;
try {
  createBookPdfPanel(document);
  pdfWorker = createBookWorker({ retainBook: true });
  pdfProof = createBookPdfControls({ root: document, controls, collection, worker: pdfWorker });
} catch {
  pdfWorker?.dispose();
  const status = document.querySelector("#book-pdf-status");
  if (status) status.textContent =
    "Book PDF proofing is unavailable. Ordinary PDF/EPUB/site exports and source editing remain available.";
}
// Font preflight owns its own client; it never cancels publication or proofs.
let fontWorker = null;
try {
  createBookFontPanel(document);
  fontWorker = createBookWorker();
  fontControls = createBookFontControls({
    root: document, controls, collection, worker: fontWorker,
    confirm: (text) => window.confirm(text),
  });
} catch {
  fontWorker?.dispose();
  const status = document.querySelector("#book-font-status");
  if (status) status.textContent =
    "Font authoring is unavailable. Existing supplied fonts, source editing and publication remain available.";
}
try {
  search = createBookSearchControls({
    root: document,
    controls,
    collection,
    confirm: (text) => window.confirm(text),
  });
} catch {
  document.querySelector("#search-status").textContent =
    "Source search is unavailable. Chapter editing, source downloads and publication remain available.";
}
try {
  createBookInspectionPanel(document);
  inspection = createBookInspectionControls({
    root: document,
    controls,
    collection,
    worker: createBookWorker({ maxOutputBytes: 2 * 1024 * 1024 }),
  });
} catch {
  const status = document.querySelector("#inspection-status");
  if (status)
    status.textContent =
      "Inspection is unavailable. Editing, local saves, preview and publication exports remain available.";
}
try {
  createBookLinkPanel(document);
  links = createBookLinkControls({
    root: document,
    controls,
    collection,
    // The original 4 MiB report and optional 2 MiB source maps are admitted
    // independently by the decoder and by both worker endpoints.
    worker: createBookWorker({ maxOutputBytes: 6 * 1024 * 1024 }),
  });
} catch {
  const status = document.querySelector("#links-status");
  if (status)
    status.textContent =
      "Expanded link checking is unavailable. Source inspection, editing, saves and publication exports remain available.";
}
// Parser warnings use the same expanded source capture as publication.
let parserDiagnosticsWorker = null;
try {
  createBookSourceDiagnosticsPanel(document);
  parserDiagnosticsWorker = createBookWorker({ maxOutputBytes: 6 * 1024 * 1024 });
  parserDiagnostics = createBookSourceDiagnosticsControls({
    root: document, controls, collection, worker: parserDiagnosticsWorker,
  });
} catch {
  parserDiagnosticsWorker?.dispose();
  const status = document.querySelector("#parser-status");
  if (status) status.textContent = "Parser diagnostics are unavailable. Use a matching renderer package to check expanded chapters.";
}

window.addEventListener("pagehide", (event) => {
  if (event.persisted) {
    sourceFolder?.suspend();
    sourceFormatting?.suspend();
    sourceRename?.suspend();
    edition?.suspend();
    sourceDirectory?.suspend();
    projectFiles?.suspend();
    sourceHistory?.suspend();
    publicationControls?.suspend();
    imageControls?.suspend();
    fontControls?.suspend();
    pdfProof?.suspend();
    links?.suspend();
    parserDiagnostics?.suspend();
    inspection?.suspend();
    search?.suspend();
    readerSearch?.suspend();
    preview?.suspend();
    library?.suspend();
    controls.suspend();
  } else {
    sourceFolder?.dispose();
    sourceFormatting?.dispose();
    sourceRename?.dispose();
    edition?.dispose();
    sourceDirectory?.dispose();
    projectFiles?.dispose();
    sourceHistory?.dispose();
    publicationControls?.dispose();
    imageControls?.dispose();
    fontControls?.dispose();
    pdfProof?.dispose();
    links?.dispose();
    parserDiagnostics?.dispose();
    inspection?.dispose();
    search?.dispose();
    readerSearch?.dispose();
    preview?.dispose();
    library?.dispose();
    controls.dispose();
  }
});
window.addEventListener("pageshow", (event) => {
  if (event.persisted) {
    sourceFolder?.resume();
    sourceFormatting?.resume();
    sourceRename?.resume();
    edition?.resume();
    sourceDirectory?.resume();
    projectFiles?.resume();
    sourceHistory?.resume();
    publicationControls?.resume();
    imageControls?.resume();
    fontControls?.resume();
    pdfProof?.resume();
    library?.resume();
    preview?.resume();
    search?.resume();
    readerSearch?.resume();
    inspection?.resume();
    links?.resume();
    parserDiagnostics?.resume();
  }
});
