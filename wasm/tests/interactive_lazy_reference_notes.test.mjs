// Hidden reference prefixes must not give hanging footnote-shaped prose the
// authority to define links. These cases mirror parser_reference_lazy_content.rs.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const code = readFileSync(new URL('../../src/interactive_renderer.js', import.meta.url), 'utf8');
const context = vm.createContext({});
vm.runInContext(code, context);
const render = source => context.parseMarkdownClient(source);

const containers = [
  ['>', '> ', text => '<blockquote>\n<p>' + text + '</p>\n</blockquote>\n'],
  ['1234.', '      ', text => '<ol start="1234">\n<li>' + text + '</li>\n</ol>\n'],
  ['> -', '>   ', text => '<blockquote>\n<ul>\n<li>' + text + '</li>\n</ul>\n</blockquote>\n'],
  ['> >', '> > ', text => '<blockquote>\n<blockquote>\n<p>' + text + '</p>\n</blockquote>\n</blockquote>\n'],
];

test('hanging footnote lookalikes retain visible content and cannot define phantom links', () => {
  for (const [opening, continuation, wrap] of containers) {
    for (const indent of ['    ', '\t']) {
      for (const newline of ['\n', '\r\n', '\r']) {
        const source = [
          opening + ' [r]: /real',
          indent + '[^note]: text',
          continuation + '[fake]: /phantom',
          '',
          '[fake] [^note] [r]',
          '',
        ].join(newline);
        assert.equal(render(source), wrap('[^note]: text\n[fake]: /phantom')
          + '<p>[fake] [^note] <a href="/real">r</a></p>\n', source);
      }
    }
  }
});

test('ordinary hanging reference definitions remain eligible after a hidden prefix', () => {
  for (const [opening, continuation] of containers) {
    for (const indent of ['    ', '\t']) {
      const source = opening + ' [r]: /real\n' + indent + '[next]: /next\n'
        + continuation + '[last]: /last\n\n[r] [next] [last]\n';
      const html = render(source);
      assert.ok(html.endsWith('<p><a href="/real">r</a> <a href="/next">next</a> '
        + '<a href="/last">last</a></p>\n'), source);
      assert.doesNotMatch(html, /\[next\]:|\[last\]:/);
    }
  }
});

test('real later footnotes retain their body and all backlinks', () => {
  for (const [opening, continuation] of containers) {
    const source = opening + ' [r]: /real\n    [^note]: text\n'
      + continuation + '[fake]: /phantom\n\n[fake] [^note]\n\n[^note]: actual body\n';
    const html = render(source);
    assert.doesNotMatch(html, /href="(?:text|\/phantom)"/);
    assert.ok(html.includes(': text\n[fake]: /phantom'), source);
    assert.ok(html.includes('<li id="fn-note"><p>actual body</p>'), source);
    assert.equal((html.match(/role="doc-noteref"/g) || []).length, 2, source);
    assert.equal((html.match(/role="doc-backlink"/g) || []).length, 2, source);
    assert.ok(html.includes('href="#fnref-1"'), source);
    assert.ok(html.includes('href="#fnref-1-2"'), source);
  }
});

test('explicit container prefixes and blank boundaries still admit genuine footnotes', () => {
  for (const [opening, continuation] of containers) {
    for (const gap of ['', continuation.trimEnd() + '\n']) {
      const source = opening + ' [r]: /real\n' + gap
        + continuation + '[^note]: actual body\n\n[^note] [r]\n';
      const html = render(source);
      assert.ok(html.includes('<li id="fn-note"><p>actual body</p>'), source);
      assert.ok(html.includes('<a href="/real">r</a>'), source);
      assert.equal((html.match(/role="doc-noteref"/g) || []).length, 1, source);
      assert.equal((html.match(/role="doc-backlink"/g) || []).length, 1, source);
    }
  }
});

test('Unicode and quoted footnote IDs cannot be stolen as ordinary references', () => {
  for (const id of ['café', '章', 'a"b']) {
    const source = '> [r]: /real\n    [^' + id + ']: /wrong\n'
      + '> [fake]: /phantom\n\n[^' + id + '] [fake]\n';
    const escaped = id.replace(/"/g, '&quot;');
    assert.equal(render(source), '<blockquote>\n<p>[^' + escaped
      + ']: /wrong\n[fake]: /phantom</p>\n</blockquote>\n<p>[^'
      + escaped + '] [fake]</p>\n', source);
  }
});

test('caret labels outside the footnote grammar remain ordinary link references', () => {
  for (const label of ['^not a note', '^', '^' + 'n'.repeat(129)]) {
    const source = '> [r]: /real\n    [' + label + ']: /target\n\n[' + label + ']\n';
    assert.ok(render(source).endsWith('<p><a href="/target">' + label + '</a></p>\n'), source);
  }
});
