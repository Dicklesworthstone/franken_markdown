// Native parser_literal_tabs.rs covers these same literal owners. Run the
// actual standalone parser used when an exported document is edited offline.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const context = vm.createContext({});
vm.runInContext(readFileSync(new URL('../src/interactive_renderer.js', import.meta.url), 'utf8'), context);
const render = source => context.parseMarkdownClient(source);

test('inline code in nested documents retains tabs and cannot grant a hidden link', () => {
  for (const source of [
    '- `α\n  \t[hidden](/wrong)\n  ω` [visible](/right)',
    '> - `α\n>   \t[hidden](/wrong)\n>   ω` [visible](/right)',
    'Use[^n].\n\n[^n]: `α\n    \t[hidden](/wrong)\n    ω` [visible](/right)',
  ]) {
    for (const newline of ['\n', '\r\n', '\r']) {
      const html = render(source.replaceAll('\n', newline));
      assert.ok(html.includes('<code>α \t[hidden](/wrong) ω</code>'));
      assert.ok(html.includes('<a href="/right">visible</a>'));
      assert.doesNotMatch(html, /href="\/wrong"/);
    }
  }
});

test('the same literal in a setext heading or ordinary wrapped prose keeps its own whitespace', () => {
  const html = render('- `α\n  \tω`\n  ---\n- *one\n  \ttwo*\n- plain\n  \tline');
  assert.ok(html.includes('<h2 id="α-ω"><code>α \tω</code></h2>'));
  assert.ok(html.includes('<li><em>one\ntwo</em></li>'));
  assert.ok(html.includes('<li>plain\nline</li>'));
});

test('block mathematics and inert raw HTML preserve the same physical line views', () => {
  const html = render('- $$\n  \tx = y\n  $$\n- <pre>\n  \t[hidden](/wrong)\n  </pre>\n- inline <a title="x\n  \ty"> *after*');
  assert.ok(html.includes('<pre class="math-source">$$\n\tx = y\n$$</pre>'));
  assert.ok(html.includes('&lt;pre&gt;\n\t[hidden](/wrong)\n&lt;/pre&gt;'));
  assert.ok(html.includes('&lt;a title=&quot;x\n\ty&quot;&gt; <em>after</em>'));
  assert.doesNotMatch(html, /href="\/wrong"/);
});

test('an authored tab and physically equivalent spaces stay distinct on adjacent literal lines', () => {
  const html = render('- `start\n  \tsame\n    same\n  end`');
  assert.ok(html.includes('<code>start \tsame   same end</code>'));
});
