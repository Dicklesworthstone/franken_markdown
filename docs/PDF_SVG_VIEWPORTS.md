# Nested SVG viewports in PDF

SVG assets can contain nested `<svg>` elements that define separate panels,
charts, or cropped illustrations. The native PDF renderer clips each nested
viewport by default, so paths, selectable labels, and embedded images stay
inside its bounds. Instantiated `<symbol>` viewports and nested SVGs inside
reused groups and symbol bodies receive the same treatment for each `<use>`
instance.

```svg
<svg width="240" height="120" xmlns="http://www.w3.org/2000/svg">
  <svg x="20" y="20" width="80" height="80" viewBox="0 0 40 40">
    <!-- The right half is outside this panel and is clipped. -->
    <rect width="80" height="40" fill="royalblue"/>
  </svg>
  <svg x="140" y="20" width="80" height="80" overflow="visible">
    <!-- This panel explicitly allows its contents to extend beyond it. -->
    <circle cx="40" cy="40" r="50" fill="orange"/>
  </svg>
</svg>
```

## Placement and overflow

The viewport uses its own `x`, `y`, `width`, and `height`, including percentages
resolved against the enclosing SVG viewport. Its clip follows ancestor and
element transforms, including rotations, reflections, and skew. The child's
`viewBox` and `preserveAspectRatio` then map its content inside that viewport;
they do not move or resize the clipping rectangle. Very small SVG user units
retain sufficient precision when a larger image placement makes them visible.

`overflow` follows the existing SVG presentation-attribute, stylesheet, inline
style, and CSS-variable cascade for both nested SVGs and instantiated symbols:

| Value on the viewport element | PDF behavior |
| --- | --- |
| Omitted | Clip to the nested viewport |
| `hidden`, `scroll`, `clip` | Clip to the nested viewport |
| `visible`, `auto` | Allow overflow from this viewport |
| `initial`, `unset` | Use the property's initial visible behavior |
| `inherit` | Use the parent's computed overflow value |

Overflow is not inherited unless requested. A visible parent therefore does
not change the default of a nested SVG. A visible child still remains clipped
by any enclosing clipped viewport. PDF has no scrolling mechanism, so `auto`
uses visible behavior, as specified by
[SVG 2 overflow rules](https://www.w3.org/TR/SVG2/render.html#OverflowAndClipProperties).
An invalid declaration leaves the earlier valid value in effect.

Each `<use>` instance resolves the referenced symbol's viewport dimensions in
the enclosing SVG coordinates, honoring instance width/height overrides and
the symbol's `viewBox` and `preserveAspectRatio`. The use transform and position,
followed by the symbol's own transform, establish the viewport frame before the
viewBox maps its contents. Two uses of the same symbol keep separate clips.
Overflow on `<use>` does not replace the symbol's default; a symbol can request
it explicitly with `overflow="inherit"`.

Clipping remains active when rendering switches between paths, text, raster
images, and embedded vector images. Closing a nested viewport restores its
parent's clip for following siblings. The outer SVG image keeps its existing
placement and cropping behavior.

## Links and parser limits

SVG link bounds are intersected with the actual transformed viewport polygons
before PDF annotations are created. The input is each element's transformed
bounding quadrilateral, rather than its painted outline. Bounds wholly outside
the visible intersection are omitted, even when the axis-aligned bounds of
rotated shapes overlap. Partially visible bounds are reduced to the remaining
region.

PDF links currently use rectangular annotations. Axis-aligned clipping produces
matching rectangular hit areas; a rotated or skewed visible region can still
have clickable corners inside its enclosing annotation rectangle. The renderer
does not emit polygonal link hit areas.

Viewport scopes have a separate admission budget, so entering and leaving a
panel does not consume its drawable-element budget. Documents continue to
accept up to 4,096 drawable elements, and reused bodies retain their existing
bounded recovery behavior. At most 64 clipped viewports can be active at once
within one parsed SVG asset. Invalid viewports and deeper clipped subtrees are
skipped, and admitted scopes are closed when malformed or truncated reused
content ends. Empty scopes alone do not turn an empty SVG into a rendered
figure.

A local `<use>` can reference an `<svg id="…">` or a `<symbol id="…">`.
The referenced element's own `x` and `y` offset its viewport within the use
instance. Percentage offsets use the enclosing viewport. Instance width and
height override the referenced dimensions. Symbol definitions paint only
at their use sites, including symbols declared inside a reused group.
Symbol reference-point attributes (`refX` and `refY`) remain unsupported. The native
renderer remains a bounded SVG subset, rather than a complete browser SVG
implementation.
