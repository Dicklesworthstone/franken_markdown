# Images in measured Flow text

Flow's measured display lists paint images inside headings, table cells, and
paragraphs that mix images with text or mathematics. Status badges and small
illustrations stay in the surrounding line instead of becoming separate
figures. The same behavior applies inside list items, blockquotes, definition
lists, and prepared footnotes.

For example:

~~~markdown
# Build [![passing](badge.svg)](https://example.test/build)

The current build ![passing](badge.svg) supports these platforms.

| Platform | Result |
|---|---|
| Linux | ![passing](badge.svg) |
| macOS | ![pending](pending.svg) |
~~~

A paragraph containing only images and whitespace keeps the existing full-size
figure layout. A standalone screenshot therefore retains its natural-size or
viewport fit.

## Size and reflow

Inline images preserve their aspect ratio and never grow beyond their natural
host-supplied dimensions. Their preferred box is capped at 1.75 times the
surrounding font size in height and 36 times that size in width. A narrower
heading, paragraph, list, quote, or table column reduces the complete box again.
These are the same cap rules used for inline PDF images, expressed in Flow's
logical layout units.

The image is an indivisible object during line breaking. Text, images, and
supported mathematical formulas share the existing bounded wrapping and final
measurement path. Table column measurement includes the images before it
chooses the shared grid; rows reserve their complete image height. A wrapped
image retains its link hit region.

When an opening or closing punctuation mark must stay attached to an image,
the complete group stays on one line. If the group cannot fit at the image's
preferred width, the image shrinks to the space left by the actual text and
formula advances. Its aspect ratio and occurrence identity remain intact.
The final width is checked again; at most four arithmetic passes repair
floating-point rounding, without additional font shaping.

Until the host resolves an occurrence, Flow paints its ordinary image
placeholder using the existing conservative intrinsic estimate. Accepting its
actual dimensions causes the next display pass to recompute the affected
geometry. Changing the viewport also fits and wraps the same occurrence again.
Neither operation rewrites the document.

With measured text ascent and descent, images align to the shared baseline and
the line grows to contain the whole image. A host that supplies advances without
vertical metrics can still paint images: the line reserves their full height
and aligns them to its bottom. Mathematics keeps its existing requirement for
measured baseline metrics; a missing metric falls back to visible formula
source without discarding neighboring images.

## Reading text and resource ownership

The public block and cell reading text still contains the original image alt
text exactly once. Empty alt remains empty, including image-only headings and
cells. Image layout never introduces an object character into display text,
heading IDs, reading nodes, copied text, or text-cluster coordinates. Images
carry their existing enclosing Markdown source spans; no exact source caret is
invented for an image.

Each occurrence retains its existing asset request ID, even when several images
have the same destination. Links retain the normal Flow activation policy.
Existing asset count, payload, dimension, generation, and display-item limits
continue to apply. A stale response cannot resolve a replacement generation.
Painting an image does not fetch it or grant access to its destination: the
host still owns authorization and decoding.

This behavior is available through both measured APIs,
`to_shaped_display_list` and `to_styled_display_list`; the latter retains inline
styles and active link geometry. `to_display_list` also retains image boxes, with its existing approximate text
geometry and no font lookup. Parent reading text and heading anchors are the
same on both paths. Source Markdown, publication resource ownership,
and the public inline-run type remain unchanged.

## Regression coverage

The focused tests in `tests/flow_inline_images.rs` exercise actual
display output for linked heading/table images, adjacent decorative occurrences,
mixed prose/list/quote content, unchanged standalone figures, narrow lines with
mathematics, optional host metrics, source and reading text, generation changes,
long alt text, fractional fit precision, budget rejection, definition-list metadata
ownership, and image visibility in the estimate-only adapter.

~~~sh
cargo test --no-default-features --test flow_inline_images
~~~

