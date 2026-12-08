// Run the production offline editor parser. URI syntax ownership must stay
// independent of HTML URL admission, especially inside another link label.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const context = vm.createContext({});
vm.runInContext(readFileSync(new URL('../src/interactive_renderer.js', import.meta.url), 'utf8'), context);
const render = source => context.parseMarkdownClient(source);

test('angle URIs own Unicode whitespace throughout their literal destinations', () => {
  for (const character of ['\u00a0', '\u1680', '\u2003', '\u2028', '\u2029', '\u202f', '\u3000']) {
    const destination = 'https://example.test/a' + character + 'b?q=one&two=three';
    const attribute = destination.replaceAll('&', '&amp;');
    assert.equal(render('<' + destination + '>'),
      '<p><a href="' + attribute + '">' + attribute + '</a></p>\n');
  }
  const destination = 'https://example.test/trailing\u00a0';
  assert.equal(render('<' + destination + '>'),
    '<p><a href="' + destination + '">' + destination + '</a></p>\n');
});

test('a Unicode angle URI prevents an enclosing link from taking its target', () => {
  const destination = 'https://example.test/a\u00a0b';
  assert.equal(render('[outer <' + destination + '>](/outside)'),
    '<p>[outer <a href="' + destination + '">' + destination + '</a>](/outside)</p>\n');
  assert.equal(render('![<' + destination + '>](picture.png)'),
    '<p><img src="picture.png" alt="' + destination + '"></p>\n');
  assert.equal(render('`<' + destination + '>`'),
    '<p><code>&lt;' + destination + '&gt;</code></p>\n');
});

test('URI recognition does not relax unsafe-scheme or control-character URL admission', () => {
  for (const destination of [
    'javascript:alert\u00a0(1)',
    'https://example.test/a\u0085b',
    'https://example.test/a\u009fb',
  ]) {
    assert.equal(render('[outer <' + destination + '>](/outside)'),
      '<p>[outer &lt;' + destination + '&gt;](/outside)</p>\n');
  }
});

test('ASCII exclusions and the separate email grammar still reject invalid angle targets', () => {
  for (const character of [' ', '\t', '\u0001', '\u000b', '\u000c', '\u001f', '\u007f']) {
    assert.doesNotMatch(render('<https://example.test/a' + character + 'b>'), /<a\b/);
  }
  assert.doesNotMatch(render('<reader@\u00a0example.test>'), /<a\b/);
});

test('empty leading domain labels remain source text in offline exports', () => {
  for (const source of ['www./path', 'www.?query', 'www.:443', 'www..example', 'www.-.example',
    'https://.example/path', 'user@.example', 'mailto:user@.example.test', 'xmpp:user@.example.test/chat']) {
    assert.equal(render(source), '<p>' + source + '</p>\n');
  }
  for (const source of ['www.-example', 'www.first..example/path', 'www._alpha.beta.gamma']) {
    assert.equal(render(source), '<p><a href="http://' + source + '">' + source + '</a></p>\n');
  }
});

test('compact address lists link each recipient and leave separators in the prose', () => {
  assert.equal(render('a@one.test,b@two.test;MAILTO:c@three.test,xmpp:d@four.test/chat'),
    '<p><a href="mailto:a@one.test">a@one.test</a>,<a href="mailto:b@two.test">b@two.test</a>;' +
    '<a href="MAILTO:c@three.test">MAILTO:c@three.test</a>,xmpp:d@four.test/chat</p>\n');
});

test('a timing report with literal comparisons keeps its prose and final Markdown link', () => {
  const lines = Array.from({length: 1600}, (_, i) => 'Run ' + (i + 1) + ' met the target < 200 ms.');
  const source = lines.join('\n') + '\nSee [measurement notes](/notes).';
  const expected = lines.join('\n').replaceAll('<', '&lt;');
  assert.equal(render(source), '<p>' + expected + '\nSee <a href="/notes">measurement notes</a>.</p>\n');
});

test('an incomplete angle target leaves the next email or URI available', () => {
  for (const [target, url] of [['reader@example.test', 'mailto:reader@example.test'],
    ['https://example.test/é', 'https://example.test/é']]) {
    assert.equal(render('Compare a<b<' + target + '>.'),
      '<p>Compare a&lt;b<a href="' + url + '">' + target + '</a>.</p>\n');
  }
});
