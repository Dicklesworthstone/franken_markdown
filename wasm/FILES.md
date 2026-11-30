# Editable Markdown files in the browser

The ordinary HTML/PDF demo at `demo/index.html` has an **Open and save a Markdown
file directly** panel. The Flow demo at `demo/flow-canvas.html` has a **Direct
Markdown file saving** panel beside its original-source controls. Both use the
same bounded file transaction engine, independently of rendering: a failed
preview does not prevent saving or recovering source. This workflow belongs to
these served demos; it does not add native file-picker access to downloaded
standalone workspaces.

**Open editable Markdown** connects one explicitly selected file. **Save current
file** writes the current source back to that file. **Save Markdown as…** chooses
a destination, confirms replacement of nonempty contents, and connects the new
file only after the write is verified. Ctrl/Cmd+S saves; Shift+Ctrl/Cmd+S chooses a
destination. A renamed source filename requires Save as rather than silently
writing the old file.

These controls require a secure page and the browser's file-picker APIs. Their
availability is detected separately; unsupported browsers retain the ordinary
file input and source downloads. In the ordinary demo, **Download Markdown** and
the Save shortcut request an immediate source download. In Flow, the shortcut
prepares the **Download** link. Neither requesting nor preparing a download
proves that a file was saved, so it never marks a disk baseline as saved.
Native pickers and permission requests are initiated from the click/key action.
No automatic saves to user-selected files occur.

## Source fidelity and document ownership

Direct file operations admit `.md`, `.markdown`, and `.txt` files up to 4 MiB.
Names and source use the existing validation code. Malformed UTF-8 files,
unpaired editor surrogates, over-budget source, and invalid names are refused
without discarding editor text. File type validation is deliberately conservative:
Save as will not overwrite an HTML, script, binary, or unsupported-encoding file.

The original UTF-8 BOM and line endings survive while the imported textarea view
is unchanged. Edited source follows the existing textarea's LF convention;
returning to the exact imported view restores the original source bytes. Writes
use transparent Blob line endings, not operating-system newline conversion.
In Flow, applying an external-change review also retains exact source bytes for
the applied view. Bounded before/after byte anchors preserve those bytes through
ordinary undo/redo while retained, including repeated reviewed text edits. A
change only to line-ending bytes can have the same normalized textarea view;
the reviewed bytes are kept, but there is no separate visible-text undo step
for that byte-only change.

Saving does not replace the source document, clear undo/redo, revoke image
access, or restart the renderer. Successful Save as changes only the filename
and the file association. Open and Reload use the established document-replacement
transaction: they explicitly confirm replacing edits and revoke the previous
document's image access. Flow also clears document-local undo history. The
ordinary demo turns off raw HTML and retires the previous document's render and
offline-workspace exports, while keeping its rendering preferences. Importing through the
ordinary file input or restoring a browser draft disconnects the previous file;
a filename alone never grants permission to overwrite it.

## External changes and uncertain saves

Each connected file has a private exact-source baseline. Size and modification
time alone are not used to decide whether a file changed. Save compares current
disk contents with that baseline before opening a writer, after opening it, and
after staging source but before closing it. Writes request an exclusive browser
writer and a replacement stream rather than appending to previous contents.
Every pre-close asynchronous step also checks the editor revision and document
identity. Changed source, imports, text composition, disconnection, or suspension
abort the staged writer instead of committing an older captured revision.

Only a completed close followed by matching read-back verifies a write.
Edits made while close is already underway remain in the editor and remain
unsaved. A failed close or unverifiable read-back is shown as **uncertain**, not
saved; current-file retries are paused rather than automatically repeated.

When a disk conflict or uncertain outcome occurs, **Keep editing** leaves edits
untouched. **Download recovery Markdown** in the ordinary demo requests a separate
source download; **Prepare recovery download** in Flow prepares its existing
download link. Neither changes the connected file or marks it saved. Save as can
write a different file. Selecting another
handle for the same file cannot bypass a conflict: actual file-entry identity is
checked. **Reload file version** is an explicit discard/reopen operation, with a
second disk comparison after confirmation so a changing file is not installed
from an outdated read.

### Review and merge external changes

Both demos' **Review external changes** reads the connected file and compares
three exact source versions: the last disk baseline, your current editor, and the
current disk version. You can review before attempting Save, or use it to resolve
a conflict found during Save. Review does not change the editor, request write
permission, or open a writable file stream.

Independent edits are combined, including separate word changes within a
paragraph when the bounded source merger can establish their positions. The
combined Markdown appears for review. Overlapping edits show their previous,
editor, and disk text; choose **Keep editor text**, **Use disk text**, or **Use
custom text** for every conflict. The same bounded merger used by book-source
reconciliation preserves unchanged text and never inserts conflict markers into
your Markdown. If its work, line, or conflict limits prevent a safe plan, the
review asks for an explicit complete-source choice instead of guessing or
silently dropping part of a document. All resulting text still has to satisfy
the existing Unicode and 4 MiB UTF-8 source limits.

**Apply review to editor** re-reads the exact disk contents and checks the source,
filename, file association, and editor access again. If either side changed,
review again. Applying keeps the current document's title, authoring grammar,
publishing settings, and image grants. The normal preview, draft, and download
invalidation listeners receive that edit. In Flow, the edit also participates in
its source undo/redo history. The ordinary HTML/PDF demo preserves the exact
reviewed BOM and line terminators for source downloads and subsequent file saves,
even when its textarea displays normalized newlines. **Discard review**
leaves editor and disk untouched. Changing the source or filename,
importing/restoring a document, disconnecting, or suspending the page retires the
review. Completing a custom-text composition is required before Apply.

Applying does **not** save a file. It advances the comparison baseline only to
the disk version that was just reviewed and rechecked. Any combined editor
changes remain unsaved; use **Save current file** to write and verify them through
the normal save transaction. If the chosen result already equals disk, the panel
reports that match without claiming a write. A later external change is still
detected by Save. An **uncertain** previous write cannot be cleared by merging:
keep a recovery copy, then explicitly reload or save to a different file.

Both demos also retain explicit reload, save-elsewhere, and recovery-download
conflict options. Reviewing and applying remain available when rendering fails;
renderer startup never acquires file-write permission.

These checks are **not an operating-system-wide compare-and-swap**. Another
application can write between the final comparison and close, and exclusive
writer behavior depends on browser support. A successful read-back is evidence
about that completed operation, not continuous monitoring or a guarantee against
later external writes. Keep important work backed up, especially when another
application is editing the same file. A native Save as picker may create an empty
file entry before subsequent confirmation or validation is cancelled; refusing a
write means no source bytes were committed, not that the picker created no entry.

## Permissions and lifecycle

File handles and disk baselines remain private to the current page session.
Pending review baselines and decisions are also session-only. They are never
included in drafts, worker messages, source downloads, or local
storage. **Disconnect file** drops the application's association; it does not
revoke any site permission retained by the browser. Manage those permissions in
the browser's settings.

Page suspension, including the back/forward-cache lifecycle, drops file access.
Only the existing in-memory source may be retained when returning; reopening is
required to reconnect a file. No unload save is attempted or claimed. A
before-unload warning is attached after edits when unsaved work or a pending or
uncertain write exists, and removed when no longer needed. Browser leave-page
warnings are best-effort and are not a backup mechanism.

The separate local-draft feature remains opt-in and source-only. Saving a draft
is not saving a connected disk file, and saving a disk file does not imply that a
browser draft was updated. No source or file bytes are uploaded by these tools.

## Verification

```sh
node --test --test-concurrency=1 wasm/tests/flow_file_*.test.mjs wasm/tests/demo_file_*.test.mjs
```

The Node suites exercise the production file session, both demo panels, the
ordinary demo's source/draft/export integration, Flow's original-source
controller, and undo/redo controller. File-system, permission, and DOM doubles are
explicit; native Node File, Blob, UTF-8 codecs and Blob URLs are used. Tests cover
same-size external edits, staged-write aborts, picker/confirmation races,
same-entry Save as conflicts, newer edits during close, uncertain saves,
composition, restoration, downloads and disposal. The ordinary-demo checks also
cover BOM/CRLF preservation, source replacement during focus, synchronous native
picker invocation, temporary access changes, rendering failures, and file saving
while an offline workspace is prepared. Package tests check the actual
entrypoint, manifest and both assemblers; they do not substitute for a generated
WASM package build.
Both demos' merge checks exercise the real bounded merger and source controllers,
including editor-only Apply followed by explicit Save, conflict choices, custom
resolution and composition, repeated BOM/CRLF byte restoration, budget refusal,
changed-disk rechecks, same-length edits and same-name replacements during reads,
stale decisions and editor access, callback reentry, resource preservation, and
suspension. Flow additionally checks its undo history. These use the same explicit
file-system/DOM doubles; they do not establish native browser file permissions.

Native file-picker UX, user-visible filesystem permissions, real writable-stream
locking, actual back/forward caching, assistive-technology behavior, and
Rust/WASM rendering require separate platform acceptance. A local Chromium
attempt was blocked by the environment's managed URL policy before the test page
loaded; it provides no passing native-browser evidence for this change.
