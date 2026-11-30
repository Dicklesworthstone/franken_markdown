// Run the standalone editor renderer on the literal list-code cases also
// exercised by tests/parser_list_code_blanks.rs in the native parser.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const context = vm.createContext({});
vm.runInContext(readFileSync(new URL('../src/interactive_renderer.js', import.meta.url), 'utf8'), context);
const render = source => context.parseMarkdownClient(source);

test('blank lines in indented list code preserve bytes without loosening the list', () => {
  for (const marker of ['-', '+', '*', '1.', '23)']) {
    const indent = ' '.repeat(marker.length + 5);
    for (const blank of ['', '  ', '\t', ' \t ', '\t\t']) {
      const html = render(marker + '     first\n' + indent + blank + '\n' + indent + 'second\n' + marker + ' tail');
      assert.ok(html.includes('<pre><code>first\n' + blank + '\nsecond\n</code></pre>'));
      assert.ok(html.includes('<li>tail</li>'));
    }
  }
});

test('a tab crossing list and code indentation leaves only its remaining columns', () => {
  const html = render('-     first\n\t\t\t\n      second\n- tail');
  assert.ok(html.includes('<pre><code>first\n  \t\nsecond\n</code></pre>'));
  assert.ok(html.includes('<li>tail</li>'));
  assert.ok(render('-\t\t\tfirst').includes('<pre><code>  \tfirst\n</code></pre>'));
});

test('tabbed code survives edits across task, nested list and quote boundaries', () => {
  for (const source of [
    '-     \tα\n      \t \n      \tω\n- tail',
    '- [x]     \tα\n      \t \n      \tω\n- tail',
    '- -     \tα\n        \t \n        \tω\n  - tail',
    '> -     \tα\n>       \t \n>       \tω\n> - tail',
  ]) {
    const html = render(source.replaceAll('\n', '\r\n'));
    assert.ok(html.includes('<pre><code>\tα\n\t \n\tω\n</code></pre>'), source);
    assert.ok(html.includes('<li>tail</li>'), source);
  }
});

test('true separators still loosen direct lists and close unmarked quotes', () => {
  for (const after of ['  prose', '  # heading', '  - nested', '- sibling']) {
    const html = render('-     first\n      \t\n' + after + '\n- tail');
    assert.ok(html.includes('<pre><code>first\n</code></pre>'), after);
    assert.ok(html.includes('<li><p>tail</p></li>'), after);
  }
  const quote = render('- >     first\n        \n  >     second\n- tail');
  assert.equal((quote.match(/<pre><code>/g) || []).length, 2);
  assert.ok(quote.includes('<li><p>tail</p></li>'));
});

test('code cannot create reference definitions or turn literal links into anchors', () => {
  const html = render('-     first\n      \t\n      [guide]: /wrong\n      [sample](/hidden)\n- [guide]\n\n[guide]: /right');
  assert.ok(html.includes('<pre><code>first\n\t\n[guide]: /wrong\n[sample](/hidden)\n</code></pre>'));
  assert.ok(html.includes('<li><a href="/right">guide</a></li>'));
  assert.doesNotMatch(html, /href="\/(wrong|hidden)"/);
});
