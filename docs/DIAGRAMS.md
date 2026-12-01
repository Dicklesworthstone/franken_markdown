# Native Mermaid diagrams

Mermaid fences use the same first-party SVG compiler in HTML, PDF, SVG posters,
and EPUB. Rendering does not load Mermaid.js, execute scripts, or contact the
network. Flowcharts (`graph`/`flowchart`), state diagrams
(`stateDiagram`/`stateDiagram-v2`), class diagrams (`classDiagram`), entity-relationship
diagrams (`erDiagram`), sequence diagrams (`sequenceDiagram`), pie charts,
timelines (`timeline`), and calendar-day Gantt charts (`gantt`) are supported.
Other diagram types retain their source as a highlighted code block.

## Flowcharts

````markdown
```mermaid
flowchart RL
    A[Start] --> B{Choose} -->|Yes| C[Finish]
    B -->|No| D[Retry]
    E["Read A --> B; keep this label"] & F[Review] --> C
```
````

Flowcharts accept `graph` or `flowchart`, with `TD`/`TB`, `BT`, `LR`, or `RL`
direction. A bare header defaults to top-to-bottom. A fence explicitly named
`flowchart` can omit the header. Newlines and semicolons separate statements;
quoted labels own their arrows, brackets, semicolons, and `%%` characters.
Outside labels, `%%` starts a line comment.

Nodes can be rectangles (`A[Text]`), rounded rectangles (`A(Text)`), stadiums
(`A([Text])`), diamonds (`A{Text}`), or circles (`A((Text))`). Identifiers use
letters, digits, `_`, `.`, and single hyphens; quote labels containing syntax
characters. A later explicit node declaration updates its label and shape,
while a bare reference keeps the existing declaration. Circle bounds include
the full label.

Supported links include solid arrows (`-->`), open lines (`---`), dotted arrows
(`-.->`) and lines (`-.-`), and thick arrows (`==>`) and lines (`===`). Text can
follow a link in pipes (`-->|Yes|`) or occur inside it (`-- Yes -->`,
`-. Yes .->`, `== Yes ==>`). Quotes also protect syntax within edge labels.
Chains retain each intermediate node; `A & B --> C & D` creates all four
connections. Acyclic joins are placed after every predecessor, and `RL`/`BT`
reverse both node positions and edge direction.

Self-loops (`A --> A`), feedback connections and connections that skip layers
use separate lanes outside the node area. Their arrows approach the destination from
its normal incoming side, and dotted, thick, open, and labeled links keep their
meaning. Return labels have their own space, and the SVG canvas expands to keep
the routes and labels visible in every direction. Horizontal layer spacing
reserves caption widths. Parallel transitions and conflicting captions also
receive separate lanes, so one transition's label cannot hide another.

A flowchart can carry its own accessible name and description. Put
`accTitle: Order fulfilment` and `accDescr: An accepted order is sent to shipping.`
on separate lines, or use a multiline `accDescr { ... }` block. The title and
description travel with the diagram in HTML, tagged PDF and SVG posters,
including diagrams with subgraphs. The maximum title is 1,024 UTF-8 bytes and
the maximum description is 4,096. Each can be supplied once.

### Subgraphs

Named subgraphs organize architecture diagrams into real containing boxes:

````markdown
```mermaid
flowchart LR
    subgraph Client[Client apps]
        UI[Browser]
    end
    subgraph Backend[Application]
        API[API] --> Worker[Worker]
        subgraph Data["Data & storage"]
            Cache[Cache]
        end
        Worker --> Cache
    end
    UI -->|request| API
    Cache -. reply .-> UI
```
````

Use `subgraph Identifier` or `subgraph Identifier[Title]`, with optional spaces
before the title. Quoted titles retain literal arrows, brackets, semicolons and
`%%` text. Each group ends with `end`; groups may be nested. A group can select
`direction TD` (or `TB`), `BT`, `LR`, or `RL`; nested groups inherit their parent's
direction unless they select their own. For example, a `direction LR` group can
contain an independent `direction BT` review sequence. The last direction
statement in a group takes effect; node labels containing `direction` remain
literal text.

As in Mermaid, if any node in a group or its descendants links outside that
group, the group inherits its parent's direction instead. This rule follows
actual node ownership, regardless of where an edge statement appears. A link
written at the root between two nodes in the same group remains internal.
Inheritance propagates through nested groups crossed by an external link;
independent groups can retain their own directions. Ordinary node-to-node links work within a group,
between groups, and across several nesting levels, including self-links,
feedback, parallel links, labels, dotted lines and thick lines.

Group IDs are also relationship endpoints: `Start --> Services --> Finish`
connects to the Services box, and `Frontend --> Backend` connects two boxes.
These links preserve the endpoint group's own local direction; its boundary
ports follow the surrounding layout. A connection into an individual node
inside the group still follows the inheritance rule above. Group endpoints
support forward references, mixed node/group chains, `&` expansion, labeled
parallel links, feedback and self-links. Nested group endpoints and relationships
between a group and its descendants use the same reserved routing channels.

The layout measures nested groups before placing their parents. Sibling groups
remain disjoint, and unrelated nodes stay outside their boxes. Titles have a
reserved band. Connections cross the necessary group boundaries through
reserved gaps and side channels, without routing through unrelated nodes or
groups. The same boxes, labels and paths reach HTML, PDF, SVG posters, EPUB and
browser Flow; Flow also preserves the exact authored source transcript.

Node identifiers remain global. An inner group claims its members before its
parent; when later groups reference a node already owned by an earlier closed
group, that ownership stays unchanged. A node first referenced outside any
group can subsequently be included in one. Later explicit node labels still
update that node. Group IDs must be unique. Bare endpoint references resolve
after all declarations, so a forward group reference never creates an extra
node. An explicitly shaped or labeled node cannot share a group ID; that
conflict retains the entire source block.

This subset admits at most 64 groups and 16 nesting levels. Each group must
contain a node or a populated child group. Invalid or root-level `direction`
statements, conflicting node/group IDs, repeated group declarations, unnamed
multiword group headings and collapsed groups retain the entire
source block.
Grouped layouts additionally stop at a canvas dimension of 1,000,000 units or
4 MiB of generated SVG. These limits prevent deeply expanded routing from
producing unbounded output. Graphs without subgraphs retain their existing
layout and rendering behavior.

Admission is bounded to 64 KiB of source, 256 nodes, 1024 expanded edges,
128 UTF-8 bytes per identifier, and 512 bytes per label. Malformed statements,
exceeded limits, and unsupported constructs retain the **entire source block**.
This includes click directives, Mermaid configuration,
extended shapes, and edge metadata. Labels are single-line plain text, escaped
for SVG. No part of an unsupported graph is silently discarded or replaced
with an invented node.

### Node and group styles

`classDef`, `class`, direct `style` statements and inline `:::` attachments
apply the same bounded presentation styles in HTML, PDF, SVG posters, EPUB and
browser Flow:

````markdown
```mermaid
flowchart LR
    subgraph Service[Order service]
        A[Receive]:::active --> B{Ready?}:::active
    end
    B --> C([Ship])
    classDef active fill:#e6f4ff,stroke:#246,color:#123,stroke-width:2px
    class C active
    style C fill:#cfc,stroke-dasharray:5 2
    style Service fill:#f8f8ff,stroke:#666,color:#333
```
````

Class definitions and assignments can precede their targets. Use
`classDef primary,secondary ...` to define several classes, `class A,B primary`
to assign one to several nodes or group boxes, or `A:::primary` directly on
any node occurrence, including a chain or `&` operand. Comma-separated class
names attach several classes to one target. Assignments resolve after all
node and group declarations; styling references never create graph members or
change group ownership. Undefined targets or classes retain the entire source.

The supported properties are `fill`, `stroke`, `color` (label ink),
`stroke-width`, and `stroke-dasharray`. Colors accept `#RGB`, `#RRGGBB`, the
standard sixteen CSS color names, `grey`, `magenta`, `cyan`, `orange`, and
`rebeccapurple`. Shape fill and stroke also accept `none` or `transparent`.
Stroke widths are decimal values from 0 through 8, with optional `px`; zero
removes the border. Dash arrays accept `none` or one to eight decimal lengths
from 0 through 128, with optional `px`, separated by spaces or escaped commas
(`stroke-dasharray:5\,2`). At least one dash length must be positive.
Completely unpainted shapes, transparent text, alpha colors, CSS functions,
font changes, selectors, animation and other properties retain the whole source
instead of producing different content in different outputs.

A `classDef default ...` applies only to targets with no named class assignment.
Named classes overlay properties in assignment order. Repeated definitions of
the same class merge properties, with the later value winning. Direct `style`
statements override class properties regardless of where the class was assigned;
repeated direct statements also merge properties. Unspecified properties keep
the diagram theme. Styling changes paint only, preserving layout, labels,
connections and accessible descriptions.

Styles admit at most 64 distinct class definitions and 1,024 expanded operations
per diagram. Each defined class, assigned target/class pair and directly styled
target counts as one operation. Each style declaration list is limited to
2,048 UTF-8 bytes; the existing source, node, group and edge bounds still apply.

The supported grammar follows the [official Mermaid flowchart syntax](https://mermaid.js.org/syntax/flowchart.html).
See [the flowchart example](../examples/flowcharts.md) for chains, grouped links,
quoted labels, and reverse directions.

## State diagrams

````markdown
```mermaid
stateDiagram-v2
    [*] --> Idle
    state "Waiting for input" as Idle
    Idle --> Check: submit
    state Check <<choice>>
    Check --> Working: accepted
    Check --> Idle: retry
    Working --> [*]: complete
```
````

Flat state machines accept the `stateDiagram` and `stateDiagram-v2` headers.
The header is required, including in a fence explicitly named `state`.
States can be introduced by transitions, declared by identifier, or given a
description with `state "Description" as Identifier` or
`Identifier: Description`. A description may follow the first use of its
state; it replaces the implicit identifier label.

Transitions use `-->` and an optional colon followed by their guard or event.
`[*]` on the left creates an initial filled circle; on the right it creates
a separate final double-circle marker. Named `<<choice>>` states draw diamonds,
and `<<fork>>`/`<<join>>` states draw bars perpendicular to the direction of
travel. A single `direction TD`, `TB`, `BT`, `LR`, or `RL` statement selects
the layout. Self-transitions, feedback, parallel transitions and branches
retain distinct connections and nonoverlapping captions.

Newlines separate statements. `%%` introduces a trailing or standalone comment,
while a quoted state description owns literal `%%` characters. Descriptions
and transition labels are single-line plain text escaped for SVG. A colon or
arrow within a transition label remains text. The same SVG scene reaches
HTML, tagged PDF, SVG posters, single-document and book EPUB, and browser
Flow's native vector paths and accessible source transcript.

Admission is bounded to 64 KiB of source, 256 states including initial/final
markers, 1024 transitions, 128 UTF-8 bytes per identifier, and 512 bytes per
label. Composite states, notes, concurrent regions, repeated descriptions,
labels on pseudostates, classes/styles, accessibility directives, configuration,
and semicolon-separated statements are outside this subset. Unsupported or
malformed input preserves the **entire source block** without a partial diagram.

The supported grammar follows the
[official Mermaid state syntax](https://mermaid.js.org/syntax/stateDiagram.html).
See [the state-machine examples](../examples/state-diagrams.md).

## Class diagrams

````markdown
```mermaid
classDiagram
    direction LR
    class Document {
        +String title
        +render() String
    }
    class Renderer {
        <<interface>>
        +render() String
    }
    Renderer <|.. HtmlRenderer : implements
    Document "1" *-- "1" HtmlRenderer : renders
```
````

The `classDiagram` header is required, including in an explicitly named
`class` fence. Classes can be declared with `class Name`, introduced by a
relationship, given a display label with `class Name["Display label"]`, or
named with backticks. Members can be written in multiline braces or as
`Name : member`. Attributes and methods occupy separate compartments;
visibility prefixes and return types remain visible. Static members use drawn
underlines; abstract methods retain their `*` classifier. Stereotypes such as
`<<interface>>` appear above the class name.

Generic declarations and member types use Mermaid's tilde notation. For example,
`class Store~T~` displays `Store<T>` while relationships and colon members still
refer to `Store`. `+List~T~ items` and `+read() List~List~T~~` retain their complete
types as `+List<T> items` and `+read() List<List<T>>`. A leading `~` still means
package visibility, so `~List~T~ items` displays `~List<T> items`. Generic arguments
can contain qualified names, nested single-argument types and array suffixes;
nesting is bounded to 16 levels. Repeated declarations of the same base class
must agree on its generic type. Display aliases retain the generic suffix, and
the combined class title has the same 512-byte limit as other labels.

Relationships retain their UML endpoints: open triangles for inheritance and
realization, filled diamonds for composition, open diamonds for aggregation,
and open arrows for association and dependency. Solid and dashed connectors,
bidirectional endpoint combinations, optional quoted multiplicities and colon
labels preserve their meaning. A single `direction TD`, `TB`, `BT`, `LR`,
or `RL` controls layout. Cycles, self-links and parallel relationships reuse
the native graph router's separate lanes.

Labels and members are escaped text. Newlines separate statements; standalone
`%%` comments are accepted. Source admission is bounded to 64 KiB, 256 classes,
1024 relationships, 128 UTF-8 bytes per identifier, 512 bytes per label or
member, 64 bytes per multiplicity, 64 members per class and 2048 members in total. Unsupported syntax or
exceeded limits preserve the **entire source block**. Namespaces, notes,
callbacks, custom styles, Mermaid configuration, comma-separated generic type
arguments and semicolon-separated statements are outside this profile.

The compiler feeds HTML, tagged PDF figures, SVG posters, EPUB chapters and
Flow's native vector scene. Flow retains the exact source as its accessible
transcript. The supported syntax is described by the
[official Mermaid class reference](https://mermaid.js.org/syntax/classDiagram.html).
See [the class diagram examples](../examples/class-diagrams.md).

## Entity-relationship diagrams

````markdown
```mermaid
erDiagram
    direction LR
    CUSTOMER {
        int id PK
        string email UK
    }
    ORDER {
        int id PK
        int customer_id FK "Account owner"
    }
    CUSTOMER ||--o{ ORDER : places
```
````

The `erDiagram` header is required, including in an explicitly named `er` fence.
An entity can stand alone, begin an attribute block or first appear in a
relationship. Double quotes allow names containing spaces and punctuation;
`CUSTOMER["Customer account"]` assigns a display alias without changing the
entity's identity. A later attribute block extends the same entity in source
order.

Attribute rows contain a type and name, optional `PK`, `FK`, or `UK` keys
(comma-separated for combinations), and an optional quoted comment. A leading
`*` on the attribute name also marks a primary key. Nullable type suffixes,
array notation and numeric type parameters such as `decimal(10,2)` remain
visible. The renderer sizes separate type, name, key and comment columns,
wraps long cells, and preserves every row.

Relationships draw their actual crow-foot endpoints:

| Left marker | Right marker | Cardinality |
|---|---|---|
| `\|o` | `o\|` | Zero or one |
| `\|\|` | `\|\|` | Exactly one |
| `}o` | `o{` | Zero or more |
| `}\|` | `\|{` | One or more |

Use `--` for an identifying relationship and `..` for a non-identifying,
dashed relationship. Each relationship requires a colon and label; quote
multiword labels or punctuation. `direction TB`, `BT`, `LR`, and `RL`
select the layout. Self-links, parallel edges and cycles keep separate routes
and captions. Endpoint symbols are ordinary vector paths and circles, so the
publication and Flow renderers receive the same notation.

Newlines separate declarations and relationships. Attribute rows can share
a line inside braces. `%%` introduces comments outside quoted text; tabs in
display labels expand to four spaces. Admission is bounded to 64 KiB of
source, 256 entities, 1024 relationships, 128 attributes per entity and 2048
attributes total, 128 UTF-8 bytes per identifier and 512 bytes per label or
comment. Flow's existing scene budgets still apply to large admitted diagrams.

Labels are escaped plain text; Markdown inside them is not interpreted.
Word aliases for cardinalities, styles, classes, interactions, configuration
and semicolon-separated statements are outside this subset. Unsupported syntax, malformed rows and exceeded limits
retain the **entire source block**. All output remains offline and uses the
shared native compiler.

See the [official Mermaid ER syntax](https://mermaid.js.org/syntax/entityRelationshipDiagram.html)
and [the entity diagram examples](../examples/entity-relationships.md).

## Sequence diagrams

````markdown
```mermaid
sequenceDiagram
    autonumber
    actor User
    participant API as Application
    User->>+API: Submit request
    loop Until accepted
        API->>API: Retry internally
        alt accepted
            API-->>User: Accepted
        else overloaded
            API-->>User: Retry later
        end
    end
    API-->>-User: Complete
    Note left of User: Keep the original request
```
````

Sequence diagrams retain participant order and explicit aliases, including a
declaration after a participant's first message. `actor` draws a person symbol.
The header is `sequenceDiagram`; an explicitly named `sequence` fence may omit
it. Newlines and semicolons separate statements, and `%%` introduces a comment
at the start of a statement. Initialization/configuration directives are not
treated as ordinary comments.

Messages distinguish solid and dotted lines (`->`, `-->`), filled arrows
(`->>`, `-->>`), open asynchronous arrows (`-)`, `--)`), crossed endpoints
(`-x`, `--x`), and bidirectional arrows (`<<->>`, `<<-->>`). Self-messages have
an outward and return path. `activate`/`deactivate` and the `+`/`-` message
suffixes draw stacked activation bars; `+` activates the recipient and `-`
deactivates the sender. An unmatched deactivation retains the whole source;
an activation left open extends to the bottom of its lifeline.

Nested `loop`, `alt`/`else`, `opt`, `par`/`and`, `critical`/`option`, and `break`
fragments draw explicit frames and branch separators, with every condition
visible. `Note left of`, `Note right of`, and `Note over` preserve their actual
placement; `over` can name one or two participants. Titles, `accTitle:` and
single-line `accDescr:` metadata are retained. The tagged PDF figure and the SVG
poster image use the accessible title (or the visible title) and description
as alternative text. If only a description is provided, it stands alone. `autonumber` starts at one, or
accepts an unsigned integer start and a positive integer increment.

Labels wrap within measured conservative boxes, participant columns make room
for message text, and the canvas includes side notes and self-messages.
`<br>`, `<br/>`, and `<br />` introduce label line breaks; other markup is
escaped. Decimal character references such as `#59;` (a literal semicolon) and
named references such as `#infin;` are decoded as text, never executable markup.

Admission is bounded to 64 KiB of source, 64 participants, 1024 events,
16 nested fragments, 32 stacked activations per participant, 128 UTF-8 bytes
per identifier, and 1024 bytes per source label. Unknown statements, malformed
branches, unsupported arrows, and exceeded bounds retain the **entire source
block**. Background `rect` blocks, participant `box` groups, participant JSON
configuration, creation/destruction, menus, central connections, half-arrows,
fractional numbering, and Mermaid initialization remain outside this subset.

The supported grammar follows the [official Mermaid sequence syntax](https://mermaid.js.org/syntax/sequenceDiagram.html).
See [the sequence example](../examples/sequence-diagrams.md) for complete
request/response, retry, and parallel-work examples.

## Pie charts

````markdown
```mermaid
pie showData title Example operating costs
    "Engineering" : 42.25
    "Operations" : 31.50
    "Support" : 26.25
```
````

The `pie` header is required. `showData` is optional and adds the original values
to the legend. An optional `title` may appear on the header or on its own line
before the data. Each data line contains a unique, nonempty double-quoted label,
a colon, and a positive decimal value with at most two decimal places. Slices
follow source order clockwise from the top. `%%` introduces a comment outside
quoted labels; the same characters inside a label remain text.

Values and totals use integer hundredths. Displayed percentages are rounded to
one decimal place, while the accessible SVG description retains every original
value. Labels and titles are escaped and wrapped; single-slice charts render a
complete circle. PDF uses native vector paths and figure tags, and EPUB declares
its inline SVG in the publication manifest.

Admission is bounded to 64 KiB of diagram source, 64 slices, 512 UTF-8 bytes per
label, and 1024 bytes of title. Each value must fit an unsigned 64-bit integer
after multiplication by 100. Invalid numbers, duplicate labels, extra directives,
or exceeded limits preserve the **entire source block** instead of drawing a
partial or misleading chart. Frontmatter configuration and Mermaid initialization
directives, including donut and legend-position customization, are not supported
and likewise retain source. Browser Flow renders supported charts as native
paths with bundled-font labels and preserves selectable diagram source; see
[the Flow diagram contract](FLOW_DIAGRAMS.md).

The supported pie grammar follows the [official Mermaid pie syntax](https://mermaid.js.org/syntax/pie.html).
See [the example document](../examples/pie-charts.md) for ready-to-render input.

## Timelines

````markdown
```mermaid
timeline
    title Release roadmap
    section Research
    Week 1 : Interview users : Compare approaches
    Week 2 : Build a prototype
           : Review findings
    section Delivery
    Week 3 : Test the release<br>Fix blocking issues
    Week 4 : Publish : Monitor feedback
```
````

The `timeline` header is required, including inside an explicitly named
`timeline` fence. A bare header and `timeline LR` lay out periods from left to
right. `timeline TD` lays them out from top to bottom, with event cards beside
their period. Period labels are arbitrary text, not parsed dates; their source
order determines the order on the time axis. Repeated period labels remain
distinct entries.

Each period line contains its label, a colon, and one or more nonempty events
separated by colons. A following line beginning with `:` adds events to that
period. `section Name` starts a group whose periods share a color and a visible
section band. Without sections, successive periods receive successive colors.
A continuation cannot cross a section boundary, and every section must contain
a period. A single optional `title` is displayed above the diagram. Blank lines
and whole-line `%%` comments are ignored; `%%` within a label remains text.

Labels wrap inside their cards. `<br>`, `<br/>`, and `<br />` introduce explicit
line breaks, including blank lines. Encode a literal colon as `#58;`, `&#58;`,
or `&#x3a;` so it does not begin another event. Named character references such
as `&amp;` and `#infin;` are also decoded as text. Other markup is escaped;
decoded markup is never interpreted as HTML or as another line break.
Nonbreaking spaces and word joiners retain their meaning. Ordinary long words
wrap at character-cluster boundaries, preserving combining marks and joined
sequences; a single cluster or nonbreaking phrase wider than its card retains
the complete source block instead of clipping text.

All publication formats use this same native vector figure. PDF embeds vector
paths and text with a figure tag, SVG posters embed the generated SVG, and EPUB
includes inline SVG with the corresponding manifest property. Flow uses native
paths and shaped text while keeping the original diagram source selectable.
Labels must be supported by the active bundled or host shaping profile; a
refused label preserves the whole source instead of publishing part of a
figure. The SVG's title and description retain the title, section labels,
periods, and every event in order.

Admission is bounded to 64 KiB of source, 64 periods, 256 events, 32 sections,
1024 UTF-8 bytes per source label or title, and 2048 wrapped text lines. A group
of periods before the first named section counts toward the section limit.
The generated canvas must also fit the shared SVG image limits: at most 16,384
pixels on either side and 100,000,000 intrinsic pixels in total. These limits
apply together, so a particularly tall or wide timeline can reach the canvas
limit before exhausting the event count.

Malformed or empty events, orphan continuations, empty sections, unsupported
directions, and exceeded limits retain the **entire source block**. Mermaid
frontmatter and initialization/configuration directives, custom styles and
classes, interactions, and `accTitle`/`accDescr` metadata are outside this
subset and likewise retain source. An explicitly named `timeline` fence owns
its grammar: a different diagram header inside it does not reinterpret the
block as another diagram type.

The supported grammar follows the [official Mermaid timeline syntax](https://mermaid.js.org/syntax/timeline.html),
including the `LR` and `TD` directions documented in Mermaid 11.14 and later.

## Gantt charts

Calendar-day and working-calendar Gantt schedules render as native figures in HTML, PDF, SVG posters,
single-document and book EPUBs, and measured Flow output. Use a `mermaid` or
`gantt` code fence; the `gantt` header is required in either case.

````markdown
```mermaid
gantt
    title Release schedule
    dateFormat YYYY-MM-DD
    todayMarker off
    excludes weekends,2026-11-11
    includes 2026-11-07
    section Preparation
    Research :done, research, 2026-11-01, 3d
    Design :active, design, after research, 1w
    Review :crit, review, 2026-11-08, 4d
    section Delivery
    Qualify :qa, after design review, 2d
    Release :milestone, after qa, 0d
```
````

Dates use the Gregorian calendar and the exact `YYYY-MM-DD` form, with valid
years from `0001` through `9999`. Durations are nonnegative integers followed
by `d` (days) or `w` (seven days). Without exclusions these are calendar days;
with exclusions, duration-based tasks extend across non-working dates. Leap
days are validated.
Optional `dateFormat YYYY-MM-DD`, `axisFormat %Y-%m-%d` and `todayMarker off`
directives must precede tasks. The chart never consults the clock; an omitted
current-day marker stays absent, and a first task without an explicit or
resolvable dependency start keeps the complete block as source.

Each task is a label, a colon, and comma-separated metadata. After optional
`done`, `active`, `crit` and `milestone` tags, these forms are supported:

| Metadata | Meaning |
| --- | --- |
| `2026-11-01, 3d` | Start on the stated date and finish three days later. |
| `2026-11-01, 2026-11-04` | Use explicit start and end dates. |
| `research, 2026-11-01, 3d` | Also give this task the unique ID `research`. |
| `after research, 1w` | Start when the named task finishes. |
| `after research design, 2d` | Start at the latest end of all named tasks. |
| `2026-11-01, until release` | Finish at the named task's start. |
| `2d` | Start at the preceding source task's end. |

IDs contain ASCII letters, digits, underscores or hyphens, with at most 128
bytes. Forward references are supported. Starts and ends are resolved
independently, so `until` can use an authored start before that task's end is
known. Missing IDs, duplicate IDs, unresolved endpoint cycles and invalid date
intervals refuse the entire figure. Rows retain source order, including across
sections; dependencies determine dates rather than reorder tasks. Dependency
arrows are not drawn.

Every status appears as visible text and in the SVG description, including
combined states. Bar colors reinforce done, active and critical states.
Milestones use diamonds at the midpoint of their stated interval; `0d` places
one on an exact date. Other tasks require a strictly positive interval. The
date axis is linear and labels each task's exact visible start and end.

Working calendars support `excludes weekends`, lowercase weekday names
(`monday` through `sunday`), and explicit dates such as `2026-11-11`. Separate
values with commas or whitespace; multiple `excludes` lines accumulate.
`includes` accepts explicit dates that override every exclusion, including a
weekday, weekend or date exclusion. Multiple `includes` lines also accumulate.
`weekend friday` makes Friday and Saturday the weekend; `weekend saturday`
selects the default Saturday and Sunday. These calendar directives apply to
the entire schedule, whether written before or after tasks.

Authored start dates stay fixed. For duration-based tasks, the scheduler counts
admitted day boundaries after that start. A one-day task starting on Friday
with excluded weekends has a Monday dependency boundary, while its visible
bar ends on Saturday before the trailing gap. The row displays both the
visible dates and `Next start: YYYY-MM-DD` when they differ. Successors use
the dependency boundary. Internal excluded dates extend a continuous bar;
shaded vertical bands identify all excluded intervals, and inclusion overrides
remove their shading. Explicit end dates and `until` deadlines stay fixed,
and zero-day milestones stay on their resolved date.

Labels support safe entities and `<br>` line breaks using the same bounded,
cluster-aware wrapping as timelines. All text remains plain text. Long labels
grow their row instead of being truncated. The complete original schedule
remains the single selectable source transcript in Flow.

The bounded subset allows 128 tasks, 32 named sections, 512 explicit dependency
references, 64 KiB of source, 1,024 characters per label, and 2,048 wrapped text
lines in total. Durations and the full displayed span are limited to 36,600
days. Calendars allow 512 exclusion/inclusion tokens and 512 merged shaded
intervals. Resolving any duration searches at most 36,600 days, so even a
calendar excluding every day terminates with a complete source fallback.
The shared SVG canvas limits also apply. Any exceeded limit retains the
entire source block.

Sub-day or fractional durations, alternative date/axis formats, other weekend
definitions, a `weekdays` exclusion keyword, vertical markers, custom styles,
interactions, frontmatter and initialization directives are outside this
subset. Unsupported syntax is preserved as highlighted code; dates are never
silently approximated. The task grammar follows the
[official Mermaid Gantt syntax](https://mermaid.js.org/syntax/gantt.html).
