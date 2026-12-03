// The saved HTML renderer keeps the same readable image descriptions and
// label punctuation as the shared native AST. Expectations come from
// parser_image_descriptions.rs and parser_link_emphasis_boundaries.rs.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const code = readFileSync(new URL('../src/interactive_renderer.js', import.meta.url), 'utf8');
const context = vm.createContext({});
vm.runInContext(code, context);
const render = (source, assets, profile) => context.parseMarkdownClient(source, assets, profile);
const escape = text => text.replace(/[&<>"']/g, ch => ({
  '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
}[ch]));
const profiles = [undefined, 'commonmark-gfm', 'gfm-plus'];

function assertDescription(label, description) {
  const forms = [
    '![' + label + '](diagram.png)',
    '![' + label + '][picture]\n\n[picture]: diagram.png\n',
  ];
  // Unescaped brackets inside a description (for example CDATA) are not
  // valid shortcut/collapsed reference labels; the explicit label still works.
  if (!/[\[\]]/.test(label)) forms.push(
    '![' + label + '][]\n\n[' + label + ']: diagram.png\n',
    '![' + label + ']\n\n[' + label + ']: diagram.png\n',
  );
  for (const source of forms) {
    for (const profile of profiles) {
      assert.equal(render(source, undefined, profile),
        '<p><img src="diagram.png" alt="' + escape(description) + '"></p>\n',
        JSON.stringify({source, profile}));
    }
  }
}

test('image descriptions omit semantic markup, hidden attributes and comments in every reference form', () => {
  for (const [label, description] of [
    ['<em>useful</em>', 'useful'],
    ["<span title='hidden'>visible</span>", 'visible'],
    ['before<!-- hidden -->after', 'beforeafter'],
    ['before<!-->after<!--->tail', 'beforeaftertail'],
    ['before<?hidden?>after', 'beforeafter'],
    ['before<!X hidden>after', 'beforeafter'],
    ['before<![CDATA[hidden]]>after', 'beforeafter'],
    ['<b>café</b> &amp; **details**', 'café & details'],
    ['before<br>after', 'beforeafter'],
  ]) assertDescription(label, description);
});

test('code, escaped HTML, entities and malformed markup retain their literal readable text', () => {
  for (const [label, description] of [
    ['\\<em>literal\\</em>', '<em>literal</em>'],
    ['&lt;em&gt;literal&lt;/em&gt;', '<em>literal</em>'],
    ['`<em>literal</em>`', '<em>literal</em>'],
    ['`<!-- literal -->`', '<!-- literal -->'],
    ['< span>literal</ span>', '< span>literal</ span>'],
    ['<span/ >literal', '<span/ >literal'],
    ['<em>text</em> and `<b>`', 'text and <b>'],
    ['&quot;quoted&quot; &amp; &lt;img onerror=&quot;wrong&quot;&gt;',
      '"quoted" & <img onerror="wrong">'],
  ]) assertDescription(label, description);
});

test('markup-only descriptions remain empty instead of disguising missing alternative text', () => {
  for (const label of [
    '<em></em>',
    '<!-- hidden -->',
    "<span title='not alternative text'></span>",
    "<img src='nested.png' alt='not Markdown description text'>",
  ]) assertDescription(label, '');
});

test('nested image and link descriptions contribute only semantic text without acquiring assets or notes', () => {
  const touched = [];
  const assets = {
    has(key) { touched.push(key); return key === 'diagram.png'; },
    get(key) { assert.equal(key, 'diagram.png'); return 'data:image/png;base64,AAAA'; },
  };
  const source = '![<b>outer</b> [<i>linked</i>](/target) ![<u>inner</u>](nested.png)'
    + ' <!-- ![hidden](hidden.png) [^n] --> [^n]](diagram.png)\n\n[^n]: Secret\n';
  assert.equal(render(source, assets),
    '<p><img src="data:image/png;base64,AAAA" alt="outer linked inner  [^n]"></p>\n');
  assert.ok(touched.length > 0);
  assert.ok(touched.every(key => key === 'diagram.png'), 'only the emitted outer image may consult assets');
  assert.equal(render('![<b>outer</b> [<i>linked</i>][target]](diagram.png)\n\n[target]: /target\n'),
    '<p><img src="diagram.png" alt="outer linked"></p>\n');
  assert.equal(render('[![alt [inner](/inside)](diagram.png)](/outside)'),
    '<p>[<img src="diagram.png" alt="alt inner">](/outside)</p>\n');
});

test('soft and hard breaks fold to spaces while code and math retain their own text', () => {
  for (const newline of ['\n', '\r\n', '\r']) {
    const source = '![soft\nline  \nhard\\\nend `literal\ncode` $a + b$](diagram.png)'
      .replace(/\n/g, newline);
    assert.equal(render(source),
      '<p><img src="diagram.png" alt="soft line hard end literal code $a + b$"></p>\n',
      JSON.stringify(newline));
  }
});

test('missing, refused and bound images expose the same description and escape it exactly once', () => {
  const source = '![<em>clear</em> &amp; `<literal>`](diagram.png "A &amp; B")';
  const alt = 'clear &amp; &lt;literal&gt;';
  assert.equal(render(source),
    '<p><img src="diagram.png" alt="' + alt + '" title="A &amp; B"></p>\n');
  assert.equal(render(source, new Map([['diagram.png', null]])), '<p>' + alt + '</p>\n');
  assert.equal(render('![<em>clear</em> &amp; `<literal>`](javascript:wrong)'),
    '<p>' + alt + '</p>\n');
  assert.equal(render(source, new Map([['diagram.png', 'data:image/png;base64,AAAA']])),
    '<p><img src="data:image/png;base64,AAAA" alt="' + alt + '" title="A &amp; B"></p>\n');
});

const literalLabels = [
  ['**a\\!\\**', '**a!**'],
  ['__"a_', '__"a_'],
  ['*_a**', '*_a**'],
  ['_«β__', '_«β__'],
  ['**é»*', '**é»*'],
  ['*/u\\``_**', '*/u``_**'],
  ['__a/u**"_', '__a/u**"_'],
];

test('link and image brackets retain punctuation flanking instead of dropping literal markers', () => {
  for (const [label, description] of literalLabels) {
    assertDescription(label, description);
    const forms = [
      '[' + label + '](/target)',
      '[' + label + '][r]\n\n[r]: /target\n',
      '[' + label + '][]\n\n[' + label + ']: /target\n',
      '[' + label + ']\n\n[' + label + ']: /target\n',
    ];
    for (const source of forms) {
      for (const profile of profiles) {
        assert.equal(render(source, undefined, profile),
          '<p><a href="/target">' + escape(description) + '</a></p>\n',
          JSON.stringify({source, profile}));
      }
    }
  }
});

test('label flanking preserves genuine styles, source whitespace, code and rejected references', () => {
  for (const [source, expected] of [
    ['**a\\!\\**', '*<em>a!*</em>'],
    ['[ **a\\!\\** ](/target)', '<a href="/target"> *<em>a!*</em> </a>'],
    ['[__foo_](/target)', '<a href="/target">_<em>foo</em></a>'],
    ['[***foo***](/target)', '<a href="/target"><em><strong>foo</strong></em></a>'],
    ['[**é** and *β*](/target)', '<a href="/target"><strong>é</strong> and <em>β</em></a>'],
    ['[`**a\\!\\**`](/target)', '<a href="/target"><code>**a\\!\\**</code></a>'],
    ['[~~foo~~](/target)', '<a href="/target"><del>foo</del></a>'],
    ['[**a\\!\\**][missing]', '[**a!**][missing]'],
    ['[![*_a**](/image)](/target)', '<a href="/target"><img src="/image" alt="*_a**"></a>'],
  ]) assert.equal(render(source), '<p>' + expected + '</p>\n', source);
});

test('surrounding raw HTML remains escaped and heading text uses descriptions exactly once', () => {
  assert.equal(render('<b>outside</b> ![<em>inside</em>](diagram.png)'),
    '<p>&lt;b&gt;outside&lt;/b&gt; <img src="diagram.png" alt="inside"></p>\n');
  assert.equal(render('# ![<b>outer</b> ![<i>inner</i>](nested.png)](diagram.png)\n\n'
    + '[jump](#outer-inner)\n'),
    '<h1 id="outer-inner"><img src="diagram.png" alt="outer inner"></h1>\n'
    + '<p><a href="#outer-inner">jump</a></p>\n');
  assert.equal(render('# [**é»*](/target) ![_«β__](/image)'),
    '<h1 id="é-β"><a href="/target">**é»*</a> <img src="/image" alt="_«β__"></h1>\n');
});

test('description collection keeps work and output admission and resets for a later document', () => {
  const bounded = vm.createContext({});
  vm.runInContext(code.replace('outputUnits: 32 * 1024 * 1024', 'outputUnits: 1000'), bounded);
  assert.throws(() => bounded.parseMarkdownClient('![' + 'a'.repeat(1001) + '](diagram.png)'),
    error => error.code === 'FMD_RENDER_LIMIT' && error.limit === 'output');
  assert.equal(bounded.parseMarkdownClient('![<b>fresh</b>](diagram.png)'),
    '<p><img src="diagram.png" alt="fresh"></p>\n');
  const work = vm.createContext({});
  vm.runInContext(code.replace('workUnits: 32 * 1024 * 1024', 'workUnits: 15000'), work);
  assert.throws(() => work.parseMarkdownClient('![' + '<em>a</em>'.repeat(1000) + '](diagram.png)'),
    error => error.code === 'FMD_RENDER_LIMIT' && error.limit === 'work');
  assert.equal(work.parseMarkdownClient('[***fresh***](/target)'),
    '<p><a href="/target"><em><strong>fresh</strong></em></a></p>\n');
});
