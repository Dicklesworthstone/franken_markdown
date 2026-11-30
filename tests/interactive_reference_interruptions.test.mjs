// Reference definitions stop at the paragraph boundary that owns their source.
// Structures were checked against CommonMark.js 0.31.2; no oracle is a dependency.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const code = readFileSync(new URL('../src/interactive_renderer.js', import.meta.url), 'utf8');
const context = vm.createContext({});
vm.runInContext(code, context);
const render = (source, profile, assets) => context.parseMarkdownClient(source, assets, profile);
const profiles = [undefined, 'commonmark-gfm', 'gfm-plus'];
const escape = text => text.replace(/[&<>"']/g, ch => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'}[ch]));

test('unfinished destinations cannot expose fenced links images or reference definitions', () => {
  const literal = '[hidden](/wrong)\n![asset](secret.png)\n[phantom]: /shadow\n';
  for (const profile of profiles) {
    for (const fence of ['~~~', '```']) {
      for (const [first, continuation] of [['', ''], ['> ', '> '], ['- ', '  '], ['> - ', '>   '], ['- > ', '  > ']]) {
        const body = '[r]:\n' + fence + 'rust\n' + literal + fence;
        const source = body.split('\n').map((line, i) => (i ? continuation : first) + line).join('\n')
          + '\n\n[r] [phantom] [safe](/actual)\n';
        let imageLookups = 0;
        const assets = {has() { imageLookups++; return true; }, get() { return 'data:image/png;base64,AAAA'; }};
        const html = render(source, profile, assets);
        assert.match(html, /<pre><code class="language-rust">\[hidden\]\(\/wrong\)\n!\[asset\]\(secret.png\)\n\[phantom\]: \/shadow\n<\/code><\/pre>/, source);
        assert.match(html, /\[r\]:/, source);
        assert.ok(html.endsWith('<p>[r] [phantom] <a href="/actual">safe</a></p>\n'), source);
        assert.doesNotMatch(html, /href="\/wrong"|href="\/shadow"|<img\b/, source);
        assert.equal(imageLookups, 0, source);
      }
    }
  }
});

test('interrupted same-line titles are rejected while next-line titles preserve the valid URL', () => {
  for (const profile of profiles) {
    for (const [open, close] of [['"', '"'], ["'", "'"], ['(', ')']]) {
      for (const separator of [' ', '\n']) {
        const source = '[r]: /wrong' + separator + open + 'unfinished\n~~~rust\n[hidden](/secret)\nend' + close
          + '\n~~~\n\n[r]: /actual\n\n[r]\n';
        const html = render(source, profile);
        const first = separator === ' '
          ? '<a href="/actual">r</a>: /wrong ' + escape(open) + 'unfinished'
          : escape(open) + 'unfinished';
        const destination = separator === ' ' ? '/actual' : '/wrong';
        assert.equal(html, '<p>' + first + '</p>\n<pre><code class="language-rust">[hidden](/secret)\nend'
          + escape(close) + '\n</code></pre>\n<p><a href="' + destination + '">r</a></p>\n', source);
      }
    }
  }
});

test('unfinished labels and titles cannot erase headings lists quotations or HTML blocks', () => {
  for (const profile of profiles) {
    for (const prefix of ['[unfinished', '[broken]:', '[broken]: /wrong "unfinished']) {
      for (const [boundary, expected] of [
        ['# Keep', '<h1 id="keep">Keep</h1>'],
        ['1. Keep', '<ol>'],
        ['- Keep', '<ul>'],
        ['> Keep', '<blockquote>'],
        ['<div>\nKeep\n</div>', '&lt;div&gt;'],
        ['<!-- Keep -->', '&lt;!-- Keep --&gt;'],
      ]) {
        const source = prefix + '\n' + boundary + '\nend"\n\n[safe](/actual)\n';
        const html = render(source, profile);
        assert.ok(html.startsWith('<p>' + escape(prefix) + '</p>\n'), source);
        assert.ok(html.includes(expected), source);
        assert.doesNotMatch(html, /href="\/wrong"/, source);
        assert.ok(html.endsWith('<p><a href="/actual">safe</a></p>\n'), source);
      }
    }
  }
});

test('setext underlines retain their headings and never become invisible reference URLs', () => {
  for (const profile of profiles) {
    for (const [underline, level] of [['=', 1], ['===', 1], ['-', 2], ['---', 2]]) {
      const source = '[r]:\n' + underline + '\n\n[r]\n';
      assert.equal(render(source, profile), '<h' + level + ' id="r">[r]:</h' + level + '>\n<p>[r]</p>\n', source);
    }
  }
});

test('indented escaped and noninterrupting lines remain genuine reference content', () => {
  for (const profile of profiles) {
    for (const [continuation, decoded] of [
      ['    # heading', '    # heading'], ['    ~~~ fence', '    ~~~ fence'],
      ['\\# heading', '# heading'], ['\\``` fence', '``` fence'],
      ['2. ordered text', '2. ordered text'], ['*', '*'], ['<span>', '<span>'],
    ]) {
      const source = '[r]: /actual "first\n' + continuation + '\nlast"\n\n[r]\n';
      assert.equal(render(source, profile), '<p><a href="/actual" title="first\n' + escape(decoded) + '\nlast">r</a></p>\n', source);
    }
    for (const [raw, destination] of [
      ['/actual', '/actual'], ['    /actual', '/actual'], ['\\```', '```'], ['    ~~~', '~~~'], ['<span>', 'span'],
    ]) {
      const source = '[r]:\n' + raw + '\n\n[r]\n';
      assert.equal(render(source, profile), '<p><a href="' + destination + '">r</a></p>\n', source);
    }
  }
});

test('three-space block starts stay outside references while four-space lines stay inside', () => {
  for (const profile of profiles) {
    for (const marker of ['# Keep', '~~~rust', '---', '> Keep']) {
      for (const spaces of ['', ' ', '  ', '   ']) {
        const source = '[r]: /wrong "first\n' + spaces + marker + '\nlast"\n\n[r]\n';
        assert.doesNotMatch(render(source, profile), /href="\/wrong"/, source);
      }
      const source = '[r]: /actual "first\n    ' + marker + '\nlast"\n\n[r]\n';
      assert.match(render(source, profile), /href="\/actual"/, source);
    }
  }
});

test('Unicode CRLF containers and thousands of interrupted candidates retain source ownership', () => {
  const unicode = '\ufeff> [réf]:\r\n> ~~~rust\r\n> [hidden](/faux)\r\n> ~~~\r\n\r\n[café](/réel)\r\n';
  assert.equal(render(unicode), '<blockquote>\n<p>[réf]:</p>\n<pre><code class="language-rust">[hidden](/faux)\n</code></pre>\n</blockquote>\n<p><a href="/réel">café</a></p>\n');
  const source = '[broken]:\n~~~\n[phantom]: /hidden\n~~~\n\n'.repeat(1024) + '[phantom] [safe](/actual)\n';
  const html = render(source);
  assert.equal((html.match(/<pre>/g) || []).length, 1024);
  assert.equal((html.match(/href=/g) || []).length, 1);
  assert.ok(html.endsWith('<p>[phantom] <a href="/actual">safe</a></p>\n'));
});
