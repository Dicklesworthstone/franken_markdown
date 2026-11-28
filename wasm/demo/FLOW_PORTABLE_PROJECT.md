# Portable Flow source projects

The Canvas editor offers two editable project downloads. A **source project**
uses the existing .fmdflow.json version-one format and includes the exact
Markdown, filename and applied publishing settings. A **portable project**
uses .fmdflow.bundle.json and also includes the current image selection and
the **Show embedded images** choice. Neither requires a running preview to
prepare or reopen.

## What is included

A portable project copies **all explicitly selected images, including unused
selections**. The existing replacement review shows the included image count
and original byte total. Opening that file and accepting the existing review
replaces the source, applied settings and selected images together. Declining,
cancelling or changing the current work while it is being read keeps the
current document and image owner.

Original selected bytes are retained exactly. GIF animation bytes, SVG source
and raster containers are not converted into screenshots or preview bitmaps.
Ordinary image-container and pixel admission still runs when the preview or a
publication consumes those bytes. Existing image budgets are unchanged:
128 images, 8 MiB per image and 32 MiB combined. The JSON file, including
base64 expansion, source and metadata, must fit within 64 MiB.

Image data already written into Markdown stays in the exact source. Its
saved enable/disable choice determines whether the demo may load those
embedded images after reopening. Disabling or revoking images never rewrites
Markdown.

The archive does not contain file or directory handles, absolute filesystem
paths, caches, workers, credentials, remote URL permission, custom loaders or
fonts. Only a selection created by the existing local-file or directory grant
constructors may be archived. No Markdown URL is fetched or opened while
preparing or reading a project.

## Logical paths

Flat selections retain their literal names and the existing fully encoded
filename aliases. Directory selections retain the display root name, each
root-relative image path, and the literal Markdown path within that root.
They use the same traversal, collision and decoding checks as an ordinary
folder selection. Restored folder images can be rebased with **Markdown file
path within that folder** without selecting the original directory again.
This also works in browsers without a directory-picker API.

## File format

The portable envelope is separate from version-one source projects:

~~~json
{
  "format": "franken-markdown-portable-flow-project",
  "schemaVersion": 1,
  "project": {
    "schema": "franken-markdown-flow-project",
    "version": 1,
    "document": { "filename": "guide.md", "source": "![Plot](plot.png)\n" },
    "settings": {}
  },
  "embeddedImages": false,
  "images": {
    "kind": "files",
    "rootName": "",
    "documentPath": "",
    "files": [
      { "path": "plot.png", "size": 1, "encoding": "base64", "data": "AQ==" }
    ]
  }
}
~~~

The one-byte payload above illustrates storage syntax, not a valid image.
Real files must pass the ordinary image loader before they produce pixels.

Directory grants use "kind": "directory" and contained logical paths such
as "images/plot.png". Sizes count original bytes, not encoded characters.
Base64 must use the standard alphabet, exact padding and canonical unused
bits. All names, metadata, aggregate sizes and encoded payloads are admitted
before decoded image buffers are allocated. Unknown fields and unsupported
versions are rejected rather than treated as new authority.

## Ownership and lifetime

Source, applied settings and image-grant identity are captured before saving.
Each selected File read physically settles before another begins. Encoding
and decoding yield in bounded chunks and recheck cancellation and ownership.
A pending cancelled read keeps its I/O slot until its underlying promise
settles; starting another operation cannot multiply unresolved reads.

Imported resources remain private until the existing replacement review is
accepted and consumed once. The shared image owner is independent of WASM,
Canvas and workers. Replacing an ordinary Markdown/source project clears
selected images; importing a portable project replaces them with its admitted
stored bytes.

Source edits, settings changes, image changes, explicit cancellation and page
suspension invalidate pending or prepared project work. **Revoke all image
access** removes selected resources and turns off embedded image loading.
Leaving or suspending the page also revokes grants and download URLs; returning
through the browser back/forward cache does not silently reauthorize them.
Preparing a download never claims it has been saved to disk.
