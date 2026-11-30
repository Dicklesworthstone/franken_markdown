// Execute the production standalone parser, which preserves math as source.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const code = readFileSync(new URL('../src/interactive_renderer.js', import.meta.url), 'utf8');
const context = vm.createContext({});
vm.runInContext(code, context);
const render = (source, assets) => context.parseMarkdownClient(source, assets);
const escape = text => text.replace(/[&<>"']/g, ch => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'}[ch]));

test('nested mathematical text owns all of its islands and Markdown lookalikes', () => {
  for (const tex of [
    'x=1\\text{ if $n_1>0$ and $m^2=4$ [hidden](/wrong)}',
    '\\textbf{Case $k_j$: \\textit{positive} **literal**}',
    '\\frac{\\text{$n$ [hidden](/wrong)}}{x}',
    'x_{\\text{{case $n$} and $m$}} **literal**',
    '\\text{escaped \\} $x$ and \\{ bracket} **literal**',
    '\\text{$$x$$ and ![hidden](wrong.png)} + y',
  ]) {
    for (const delimiter of ['$', '$$']) {
      const source = 'Before ' + delimiter + tex + delimiter + ' after.';
      const assets = {has() { assert.fail('mathematical text requested an image'); }};
      assert.equal(render(source, assets), '<p>' + escape(source) + '</p>\n', source);
    }
  }
});

test('complete mathematical labels retain their enclosing link and destination', () => {
  const tex = 'x\\text{{Case $n$} and $m$ [hidden](/wrong) ![hidden](wrong.png)}';
  for (const delimiter of ['$', '$$']) {
    const formula = delimiter + tex + delimiter;
    const assets = {has() { assert.fail('mathematical label requested an image'); }};
    assert.equal(render('[' + formula + '](/right)', assets),
      '<p><a href="/right">' + escape(formula) + '</a></p>\n');
  }
});

test('group-owned pipes retain both table columns in headers and bodies', () => {
  const tex = 'P(A|B)+\\text{{case $n|x$} and $m$ [hidden](/wrong)}';
  for (const delimiter of ['$', '$$']) {
    for (const separator of [' | ', '|']) {
      const formula = delimiter + tex + delimiter;
      const source = '| ' + formula + separator + 'Résultat |\r\n| --- | --- |\r\n| '
        + formula + separator + '[café](/réel) |\r\n';
      const html = render(source);
      assert.deepEqual([...html.matchAll(/<th>(.*?)<\/th>/gs)].map(match => match[1]),
        [escape(formula), 'Résultat']);
      assert.deepEqual([...html.matchAll(/<td>(.*?)<\/td>/gs)].map(match => match[1]),
        [escape(formula), '<a href="/réel">café</a>']);
      assert.doesNotMatch(html, /href="\/wrong"/);
    }
  }
});

test('unmatched price braces cannot hide formatting or a later formula', () => {
  for (const price of ['$5 {', '$5 \\text{', '$5 {nested {$3}', '$5 {escaped \\}']) {
    const source = 'Costs ' + price + ' and **kept** $x **literal**$.';
    assert.equal(render(source), '<p>Costs ' + price.replace('\\}', '}')
      + ' and <strong>kept</strong> $x **literal**$.</p>\n');
  }
  assert.equal(render('\\{Cost $5 and **kept** $x$}'),
    '<p>{Cost $5 and <strong>kept</strong> $x$}</p>\n');
});

test('missing outer delimiters leave following formatting and links live', () => {
  const html = render('Before $x\\text{if $n$} **kept** [guide](/ok)');
  assert.match(html, /<strong>kept<\/strong>/);
  assert.match(html, /<a href="\/ok">guide<\/a>/);
});

test('nested price candidates stay bounded and do not erase later ownership', () => {
  const prices = '$5{'.repeat(4096) + '}'.repeat(4096);
  const source = prices + ' **kept** [guide](/ok) and $x **literal**$.';
  context.source = source;
  assert.equal(vm.runInContext('parseMarkdownClient(source)', context, {timeout: 4000}),
    '<p>' + prices + ' <strong>kept</strong> <a href="/ok">guide</a> and $x **literal**$.</p>\n');
});

