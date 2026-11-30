// Keep the standalone editor aligned with the native parser's physical tab
// columns and literal source ownership. Native oracles:
// tests/parser_container_tabs.rs and tests/parser_literal_tabs.rs.
// Run with: node --test wasm/tests/interactive_container_tab_parity.test.mjs
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const code = readFileSync(new URL('../../src/interactive_renderer.js', import.meta.url), 'utf8');
const context = vm.createContext({});
vm.runInContext(code, context);
const render = source => context.parseMarkdownClient(source);
const fence = '\x60\x60\x60';
const escape = text => text.replace(/[&<>"']/g,
  ch => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'}[ch]));
const codeBlocks = source => [...render(source).matchAll(/<pre><code[^>]*>([\s\S]*?)<\/code><\/pre>/g)]
  .map(match => match[1]);

test('tabbed quote and list prefixes retain live headings and Unicode references', () => {
  for (const prefix of ['> \t', '- \t', '1. \t', '> -\t', '- >\t', '1. >\t']) {
    for (const newline of ['\n', '\r\n', '\r']) {
      const heading = '\ufeff' + prefix + '# **Heading** [doc](/target)' + newline;
      assert.ok(render(heading).includes(
        '<h1 id="heading-doc"><strong>Heading</strong> <a href="/target">doc</a></h1>'), JSON.stringify(heading));
      assert.ok(!render(heading).includes('<pre>'), JSON.stringify(heading));
      const reference = '\ufeff' + prefix + '[réad]: /réal#β' + newline + newline + '[réad]' + newline;
      assert.ok(render(reference).endsWith('<p><a href="/réal#β">réad</a></p>\n'), JSON.stringify(reference));
    }
  }
});

test('physical tab columns determine sibling lists and continuation ownership', () => {
  assert.equal(render('>  - foo\n>    - bar\n> \t - baz\n'),
    '<blockquote>\n<ul>\n<li>foo\n<ul>\n<li>bar</li>\n<li>baz</li>\n</ul></li>\n</ul>\n</blockquote>\n');
  assert.deepEqual(codeBlocks('- outer\n\n    -\titem\n\n      outside\n'), ['outside\n']);
  for (const marker of ['-', '+', '*', '1.', '23)']) {
    const close = /\d/.test(marker) ? '</ol>' : '</ul>';
    assert.ok(render(marker + '\titem\n\n  outside\n').endsWith(close + '\n<p>outside</p>\n'), marker);
    assert.ok(render(marker + '\titem\n\n\tinside\n').includes('<p>item</p>\n<p>inside</p>'), marker);
  }
});

test('nested code consumes only its structural columns and keeps complete source tabs', () => {
  const cases = [
    ['>   \tvalue\n', '  value\n'],
    ['-   \tvalue\n', '  value\n'],
    ['1.   \tvalue\n', ' value\n'],
    ['> >\t\tvalue\n', 'value\n'],
    ['- >\t\tvalue\n', 'value\n'],
    ['1. >\t\tvalue\n', '   value\n'],
    ['> - >\t\tvalue\n', '  value\n'],
    ['  ' + fence + '\n\t\tcommand\n  ' + fence, '  \tcommand\n'],
    ['   ' + fence + '\n\t \tcommand\n   ' + fence, '  \tcommand\n'],
    [' ' + fence + '\n \tcommand\n ' + fence, '\tcommand\n'],
    ['    \treturn x\n', '\treturn x\n'],
    ['\t\treturn x\n', '\treturn x\n'],
    [' \t\treturn x\n', '\treturn x\n'],
    ['   \t \tvalue\n', ' \tvalue\n'],
    ['- ' + fence + '\n  all:\n  \tcc main.c\n  ' + fence, 'all:\n\tcc main.c\n'],
    ['- ' + fence + '\n\tcommand\n  ' + fence, '  command\n'],
    ['> ' + fence + '\n> \tcommand\n> ' + fence, '\tcommand\n'],
    ['>\t' + fence + '\n>\t\tcommand\n>\t' + fence, '\tcommand\n'],
    ['- > ' + fence + '\n  > \tcommand\n  > ' + fence, '\tcommand\n'],
    ['Use [^n].\n\n[^n]: ' + fence + '\n    \tcc main.c\n    ' + fence, '\tcc main.c\n'],
    ['-\t\t\tcommand', '  \tcommand\n'],
    ['Use [^n].\n\n[^n]: -\t\t\tcommand\n', '  \tcommand\n'],
  ];
  for (const [source, expected] of cases) {
    for (const newline of ['\n', '\r\n', '\r']) {
      assert.deepEqual(codeBlocks(source.replaceAll('\n', newline)), [escape(expected)], JSON.stringify(source));
    }
  }
});

test('indented reference and checkbox text never acquire link or task authority', () => {
  for (const prefix of ['>   \t', '-   \t', '1.   \t', '> >\t\t']) {
    const source = prefix + '[hidden]: /never\n\n[hidden]\n';
    const html = render(source);
    assert.ok(codeBlocks(source)[0].includes('[hidden]: /never'), JSON.stringify(source));
    assert.ok(html.endsWith('<p>[hidden]</p>\n'), JSON.stringify(source));
    assert.ok(!html.includes('href="/never"'), JSON.stringify(source));
  }
  for (const container of ['', '> ', '- ']) {
    for (const marker of ['-', '1.', '23)']) {
      for (const padding of [' \t\t', ' \t   ', '  \t\t']) {
        const source = container + marker + padding + '[x] [hidden]: /secret\n\n[hidden]\n';
        const html = render(source);
        assert.ok(codeBlocks(source)[0].includes('[x] [hidden]: /secret'), JSON.stringify(source));
        assert.ok(html.endsWith('<p>[hidden]</p>\n'), JSON.stringify(source));
        assert.ok(!html.includes('type="checkbox"') && !html.includes('href="/secret"'), JSON.stringify(source));
      }
    }
  }
});

test('tabs exposed after a task token retain code ownership and literal payload', () => {
  for (const marker of ['-', '1.', '23)']) {
    for (const padding of [' ', '  ', '   ', '    ', '\t']) {
      for (const task of ['[ ]', '[x]', '[X]']) {
        const prefix = marker + padding + task + ' ';
        const reference = prefix + '\t[hidden]: /target\n\n[hidden]';
        assert.deepEqual(codeBlocks(reference), ['[hidden]: /target\n'], JSON.stringify(reference));
        assert.ok(render(reference).endsWith('<p>[hidden]</p>\n'), JSON.stringify(reference));
        assert.ok(!render(reference).includes('href="/target"'), JSON.stringify(reference));
        assert.deepEqual(codeBlocks(prefix + '\t# Heading'), ['# Heading\n'], JSON.stringify(prefix));
        assert.deepEqual(codeBlocks(prefix + '\t\tcommand'), ['\tcommand\n'], JSON.stringify(prefix));
      }
    }
  }
});

test('literal marker-shaped prefixes remain byte-for-byte code through containers', () => {
  const body = '> \t# heading\n- \t[hidden](/never)\n  2.\tvalue\n\t-\tcode\n>>\ttext\n';
  for (const [start, prefix, end] of [
    [fence + '\n', '', fence + '\n'],
    ['> ' + fence + '\n', '> ', '> ' + fence + '\n'],
    ['- ' + fence + '\n', '  ', '  ' + fence + '\n'],
  ]) {
    const source = start + body.trimEnd().split('\n').map(line => prefix + line + '\n').join('') + end;
    assert.deepEqual(codeBlocks(source), [escape(body)], JSON.stringify(source));
    assert.ok(!render(source).includes('href="/never"'), JSON.stringify(source));
    assert.ok(!render(source).includes('<h1'), JSON.stringify(source));
  }
});

test('inline literal tabs survive lists and footnotes without activating hidden links', () => {
  for (const source of [
    '> \x60α\n> \t[hidden](/wrong)\n> ω\x60 [visible](/réel#heading)',
    '- \x60α\n  \t[hidden](/wrong)\n  ω\x60 [visible](/réel#heading)',
    'Use [^n].\n\n[^n]: \x60α\n    \t[hidden](/wrong)\n    ω\x60 [visible](/réel#heading)',
  ]) {
    for (const newline of ['\n', '\r\n', '\r']) {
      const html = render(source.replaceAll('\n', newline));
      assert.ok(html.includes('<code>α \t[hidden](/wrong) ω</code>'), JSON.stringify(source));
      assert.ok(html.includes('<a href="/réel#heading">visible</a>'), JSON.stringify(source));
      assert.ok(!html.includes('href="/wrong"'), JSON.stringify(source));
    }
  }
});

test('lazy continuation padding does not rewrite marker-shaped inline literals', () => {
  for (const [start, last] of [
    ['> \x60first\n', '> last\x60 [visible](/target)'],
    ['1234. \x60first\n', '      last\x60 [visible](/target)'],
    ['> [!NOTE]\n> \x60first\n', '> last\x60 [visible](/target)'],
    ['> - \x60first\n', '>   last\x60 [visible](/target)'],
  ]) {
    for (const middle of ['-\t[hidden](/wrong)', '>\tsecond', '23)\tsecond']) {
      for (const indent of ['    ', '\t', '  \t']) {
        const source = start + indent + middle + '\n' + last;
        const html = render(source);
        assert.ok(html.includes('<code>first ' + escape(middle) + ' last</code>'), JSON.stringify(source));
        assert.ok(html.includes('<a href="/target">visible</a>'), JSON.stringify(source));
        assert.ok(!html.includes('href="/wrong"'), JSON.stringify(source));
      }
    }
  }
});

test('literal HTML, math and multiline titles keep tabs while safe escaping stays active', () => {
  for (const [start, prefix] of [['- ', '  '], ['Use [^n].\n\n[^n]: ', '    ']]) {
    assert.ok(render(start + '<span title="first\n' + prefix + '\tsecond">value</span>')
      .includes('&lt;span title=&quot;first\n\tsecond&quot;&gt;value&lt;/span&gt;'));
    assert.ok(render(start + '<pre>\n' + prefix + '\tliteral\n' + prefix + '</pre>')
      .includes('&lt;pre&gt;\n\tliteral\n&lt;/pre&gt;'));
    assert.ok(render(start + '$$\n' + prefix + '\tx+y\n' + prefix + '$$')
      .includes('<pre class="math-source">$$\n\tx+y\n$$</pre>'));
    assert.ok(render(start + '[doc](/target "first\n' + prefix + '\tsecond")')
      .includes('<a href="/target" title="first\n\tsecond">doc</a>'));
    assert.ok(render(start + '[doc]: /target "first\n' + prefix + '\tsecond"\n\n[doc]')
      .includes('<a href="/target" title="first\n\tsecond">doc</a>'));
  }
  assert.equal(render('[doc]: /target "first\n\tsecond"\n\n[doc]'),
    '<p><a href="/target" title="first\n\tsecond">doc</a></p>\n');
});

test('tab provenance is isolated between equal normalized lines and repeated documents', () => {
  const source = fence + '\n\tα\n' + fence + '\n\n' + fence + '\n    α\n' + fence
    + '\n\n- ' + fence + '\n  \tβ\n  ' + fence + '\n\n> ' + fence + '\n>   β\n> ' + fence
    + '\n\n' + fence + '\n    α\n' + fence + '\n';
  for (let repeat = 0; repeat < 8; repeat++) {
    assert.deepEqual(codeBlocks(source), ['\tα\n', '    α\n', '\tβ\n', '  β\n', '    α\n']);
  }
});

test('tab expansion remains budgeted and a refused document cannot leak literal state', () => {
  const small = vm.createContext({});
  vm.runInContext(code.replace('workUnits: 32 * 1024 * 1024', 'workUnits: 50000'), small);
  assert.throws(() => small.parseMarkdownClient('-\t\t\tcommand\n'.repeat(3000)),
    error => error.code === 'FMD_RENDER_LIMIT' && error.limit === 'work');
  assert.equal(small.parseMarkdownClient(fence + '\n    fresh\n' + fence),
    '<pre><code>    fresh\n</code></pre>\n');
  assert.equal(small.parseMarkdownClient(fence + '\n\tfresh\n' + fence),
    '<pre><code>\tfresh\n</code></pre>\n');
});
