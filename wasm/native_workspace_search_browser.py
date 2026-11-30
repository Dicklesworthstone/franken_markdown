#!/usr/bin/env python3
"""Exercise offline workspace search with Chromium and explicit native ABI doubles.

The production controller, serialized renderer/Blob worker, CSP, downloads and
saved-page reopening execute unchanged. This does not prove Rust extraction or
generated-WASM conformance. No browser/package install or network is required.
"""
from __future__ import annotations

import argparse
import json
import tempfile
from pathlib import Path

from playwright.sync_api import sync_playwright

import native_workspace_analysis_browser as fixture_support


SEARCH_BINDINGS = r'''
export function searchIndex(source) { throw Error('Legacy partial search must not run'); }
export function searchIndexFull(source, profile) {
  if (source.startsWith('SLOW')) {
    const until = performance.now() + 1800;
    while (performance.now() < until) { /* native CPU fixture */ }
  }
  if (source === 'ERROR') throw Error('Deliberate native search failure');
  const entries = [
    {kind: 'paragraph', anchor: '', text: 'Preamble needle before headings'},
    {kind: 'heading', level: 3, anchor: 'constructor', text: 'Code and tables 中𝄞'},
    {kind: 'paragraph', anchor: 'constructor', text: 'Code needle: const a+b = [literal];'},
    {kind: 'paragraph', anchor: 'constructor', text: 'Table needle: column cell'},
    {kind: 'paragraph', anchor: 'constructor', text: 'Math needle: x^2 and definitions'},
    {kind: 'paragraph', anchor: 'fn-note', text: 'Referenced note needle'},
    {kind: 'paragraph', anchor: 'btn-export-pdf', text: 'Host-collision needle'},
    {kind: 'paragraph', anchor: 'constructor', text: '<img src=x onerror=alert(1)> & unsafe-markup'},
    {kind: 'paragraph', anchor: 'javascript:alert(1)', text: 'untrusted-anchor'},
    {kind: 'paragraph', anchor: 'constructor', text: 'p'.repeat(81) + '𝄞' + 'q'.repeat(79) + 'boundary' + '𝄞'.repeat(90)},
  ];
  if (source === 'MANY') while (entries.length < 215) entries.push({kind: 'paragraph', anchor: 'constructor', text: 'bulk needle'});
  return JSON.stringify({schema: 'fmd-search-index-v1', fullContent: true,
    ...(profile === undefined ? {} : {profile}), entries, fixture_source: source,
    additive_field: {preserved: true}}, null, 2);
}
export const renderHtmlConfiguredProfiled = Object.defineProperty(source => result('html', source), 'length', {value: 22});
export const renderPdfConfiguredProfiled = Object.defineProperty(source => result('pdf', source), 'length', {value: 40});
'''


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--chromium', default='/usr/bin/chromium')
    parser.add_argument('--transport', choices=['file', 'content'], default='file')
    parser.add_argument('--output', type=Path, help='A new directory for retained evidence')
    args = parser.parse_args()
    directory = args.output.resolve() if args.output else Path(tempfile.mkdtemp(prefix='fmd-workspace-search-'))
    if args.output:
        directory.mkdir(parents=True, exist_ok=False)
    base_bindings = fixture_support.BINDINGS.replace("+ '<pre>'", "+ '<aside id=\"fn-note\">Note</aside><pre>'")
    fixture_support.BINDINGS = base_bindings + SEARCH_BINDINGS
    first, older = directory / 'workspace.html', directory / 'older-workspace.html'
    fixture_support.fixture(first)
    fixture_support.BINDINGS = base_bindings
    fixture_support.fixture(older)
    check_wait = fixture_support.wait_check
    checks, requests, errors, downloads = [], [], [], []
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
                                     args=['--no-sandbox', '--disable-dev-shm-usage'])
        context = browser.new_context(accept_downloads=True, viewport={'width': 1440, 'height': 1000})
        context.set_offline(True)
        context.on('request', lambda request: requests.append(request.url)
                   if request.url.startswith(('http:', 'https:')) else None)

        def open_page(path):
            page = context.new_page()
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.on('download', lambda item: downloads.append(item))
            if args.transport == 'file':
                page.goto(path.as_uri())
            else:
                page.set_content(path.read_text(encoding='utf-8'))
            assert page.evaluate('window.__fmdNativeRuntime.ready') is True
            check_wait(page, 'document.querySelector("#fmd-content iframe") !== null')
            check_wait(page, 'document.querySelector("#btn-document-lab") !== null')
            return page

        def check(label):
            checks.append(label)
            print(f'ok {len(checks)} - {label}', flush=True)

        def index(page):
            if page.locator('#fmd-document-lab').is_hidden():
                page.locator('#btn-document-lab').click()
            page.locator('#btn-lab-search').click()
            check_wait(page, 'document.querySelector("#fmd-lab-status").textContent.startsWith("Analysis complete")')
            assert page.locator('#fmd-lab-search-query').count() == 1

        def find(page, text):
            page.locator('#fmd-lab-search-query').fill(text)
            page.locator('#fmd-lab-search-query').press('Enter')

        def report(page):
            with page.expect_download() as event:
                page.locator('#btn-lab-download').click()
            assert event.value.suggested_filename == 'Fixture.search.json'
            target = directory / f'{len(downloads)}-search.json'
            event.value.save_as(target)
            return json.loads(target.read_bytes())

        page = open_page(first)
        original_payload = page.locator('#fmd-native-runtime').text_content()
        index(page)
        packet = report(page)
        assert packet['fixture_source'] == fixture_support.SOURCE
        assert packet['fullContent'] is True and 'profile' not in packet
        assert packet['additive_field'] == {'preserved': True}
        assert 'code, tables, definitions, math and referenced notes' in page.locator('#fmd-lab-output').inner_text()
        check('search uses full native index and exact BOM/CRLF/non-BMP source without changing saved data')

        find(page, 'NEEDLE')
        assert page.locator('#fmd-lab-search-results li').count() == 6
        assert '6 matching content entries' in page.locator('#fmd-lab-search-status').inner_text()
        for literal in ['a+b', '[literal]', 'x^2', '中𝄞']:
            find(page, literal)
            assert page.locator('#fmd-lab-search-results li').count() == 1
        find(page, 'nomatch.*')
        assert page.locator('#fmd-lab-search-results li').count() == 0
        check('case-insensitive literal queries include code, tables, math and Unicode without regex interpretation')

        find(page, 'unsafe-markup')
        assert '<img src=x onerror=alert(1)>' in page.locator('#fmd-lab-search-results').inner_text()
        assert page.locator('#fmd-lab-search-results img,#fmd-lab-search-results a,#fmd-lab-search-results script').count() == 0
        find(page, 'boundary')
        assert page.evaluate('''() => Array.from(document.querySelector('#fmd-lab-search-results p').textContent)
          .every(c => c.codePointAt(0) < 0xd800 || c.codePointAt(0) > 0xdfff)''')
        assert 'boundary' in page.locator('#fmd-lab-search-results p').inner_text()
        check('untrusted content stays plain text and excerpts preserve Unicode scalar boundaries')

        for query, target in [('Referenced note', 'fn-note'), ('Host-collision', 'btn-export-pdf'), ('Code needle', 'constructor')]:
            find(page, query)
            before = len(downloads)
            page.locator('#fmd-lab-search-results button').first.click()
            check_wait(page, f'document.querySelector("#fmd-content iframe").contentDocument.activeElement.id === {json.dumps(target)}')
            assert len(downloads) == before
        find(page, 'Preamble')
        page.locator('#fmd-lab-search-results button').click()
        check_wait(page, 'document.querySelector("#fmd-content iframe").contentDocument.activeElement.tagName === "BODY"')
        find(page, 'untrusted-anchor')
        page.locator('#fmd-lab-search-results button').click()
        check_wait(page, 'document.querySelector("#fmd-lab-status").textContent.includes("not available")')
        check('search navigation resolves only current preview IDs, referenced notes and document start')

        # Hold the actual preview boundary to test a pending navigation, without
        # replacing the production navigation/controller or matching code.
        for change in ['input', 'silent-query', 'close']:
            index(page); find(page, 'Code needle')
            page.evaluate('''() => {const native = window.__fmdNativeRuntime;
              window.originalRender = native.render;
              native.render = (...args) => new Promise(resolve => {
                window.releasePreview = () => {
                  native.render = window.originalRender;
                  const result = native.render(...args); resolve(result); return result;
                };
              });
            }''')
            page.locator('#btn-zoom-in').click()
            page.locator('#fmd-lab-search-results button').click()
            if change == 'input':
                page.locator('#fmd-lab-search-query').fill('different')
            elif change == 'silent-query':
                page.evaluate('document.querySelector("#fmd-lab-search-query").value = "silent"')
            else:
                page.locator('#btn-lab-close').click()
            page.evaluate('window.releasePreview()')
            check_wait(page, 'document.querySelector("#fmd-content").getAttribute("aria-busy") === "false"')
            check_wait(page, 'document.querySelector("#fmd-content iframe").contentDocument.readyState === "complete"')
            assert page.evaluate('document.querySelector("#fmd-content iframe").contentDocument.activeElement.id') != 'constructor'
        check('query changes and panel closure retire navigation waiting on a preview')

        for action in ['cancel', 'edit', 'silent-edit', 'round-trip', 'close', 'suspend', 'compose']:
            if page.locator('#fmd-document-lab').is_hidden():
                page.locator('#btn-document-lab').click()
            page.locator('#fmd-editor').fill('SLOW ' + action)
            page.locator('#btn-lab-search').click()
            check_wait(page, 'window.__fmdNativeRuntime.analysisPending')
            assert page.locator('#btn-export-pdf').is_disabled()
            page.evaluate('window.heartbeat = false; setTimeout(() => {window.heartbeat = true}, 20)')
            check_wait(page, 'window.heartbeat', seconds=1)
            if action == 'cancel':
                page.locator('#btn-lab-cancel').click()
            elif action == 'edit':
                page.locator('#fmd-editor').fill('EDIT edit')  # same source length
            elif action == 'silent-edit':
                page.evaluate('document.querySelector("#fmd-editor").value = "EDIT silent-edit"')
            elif action == 'round-trip':
                page.evaluate('''() => {const e = document.querySelector('#fmd-editor'), original = e.value;
                  e.value = 'intermediate'; e.dispatchEvent(new Event('input', {bubbles: true}));
                  e.value = original; e.dispatchEvent(new Event('input', {bubbles: true}));}''')
            elif action == 'close':
                page.locator('#btn-lab-close').click()
            elif action == 'suspend':
                page.evaluate('window.dispatchEvent(new Event("pagehide"))')
            else:
                page.evaluate('document.querySelector("#fmd-editor").dispatchEvent(new CompositionEvent("compositionstart"))')
            check_wait(page, '!window.__fmdNativeRuntime.analysisPending')
            assert page.locator('#btn-lab-download').is_disabled()
            assert page.locator('#fmd-lab-output').inner_text() == ''
            if action == 'suspend':
                page.evaluate('window.dispatchEvent(new Event("pageshow"))')
            elif action == 'compose':
                page.evaluate('document.querySelector("#fmd-editor").dispatchEvent(new CompositionEvent("compositionend"))')
        check('blocking native search is cancellable and stale source, lifecycle and composition work never publishes')

        page.locator('#fmd-editor').fill('ERROR')
        if page.locator('#fmd-document-lab').is_hidden():
            page.locator('#btn-document-lab').click()
        page.locator('#btn-lab-search').click()
        check_wait(page, 'document.querySelector("#fmd-lab-status").textContent.startsWith("Analysis failed")')
        assert page.locator('#btn-lab-search').is_enabled()
        page.locator('#fmd-editor').fill('MANY'); index(page); find(page, 'needle')
        assert page.locator('#fmd-lab-search-results li').count() == 200
        assert '211 matching content entries; showing the first 200' in page.locator('#fmd-lab-search-status').inner_text()
        assert len(report(page)['entries']) == 215
        assert page.locator('#fmd-native-runtime').text_content() == original_payload
        check('native failures allow explicit retry; visible results are bounded while JSON retains the complete index')

        # A source-only replacement preserves the exact byte-derived anchor and
        # discards every result even when the new file has the same name.
        imported = '\ufeff# Imported 中𝄞\r\n\r\nDefinition needle\r\n'
        for content in [imported, imported.replace('Imported', 'Replaced')]:
            page.locator('#fmd-source-picker').set_input_files({'name': 'same.md', 'mimeType': 'text/markdown', 'buffer': content.encode('utf-8')})
            check_wait(page, 'document.querySelector("#fmd-lab-output").textContent === ""')
            index(page)
            assert report(page)['fixture_source'] == content
        check('same-name source replacements invalidate search and preserve exact BOM/newline anchors')

        # Use the shipped settings UI and native worker preflight. The native
        # profiled render fixture deliberately has the supported ABI arities.
        page.locator('#btn-document-settings').click()
        page.locator('#fmd-document-settings select[name="profile"]').select_option('commonmark-gfm')
        page.locator('#fmd-document-settings button[type="submit"]').click()
        check_wait(page, 'window.__fmdNativeRuntime.settings.profile === "commonmark-gfm"')
        assert page.locator('#fmd-lab-output').inner_text() == ''
        index(page)
        assert report(page)['profile'] == 'commonmark-gfm'
        check('committed grammar changes invalidate the old index and reach the full native search binding')

        find(page, 'needle')
        with page.expect_download() as event:
            page.locator('#btn-save-html').click()
        saved = directory / 'saved-workspace.html'; event.value.save_as(saved)
        page.close()
        reopened = open_page(saved)
        assert reopened.locator('#btn-document-lab').count() == 1
        assert reopened.locator('#fmd-document-lab').count() == 1
        assert reopened.locator('#fmd-document-lab').is_hidden()
        assert reopened.locator('#fmd-lab-output').inner_text() == ''
        assert not reopened.evaluate('window.__fmdNativeRuntime.analysisPending')
        index(reopened)
        packet = report(reopened)
        assert packet['fixture_source'] == imported.replace('Imported', 'Replaced')
        assert packet['profile'] == 'commonmark-gfm'
        find(reopened, 'Referenced note')
        reopened.locator('#fmd-lab-search-results button').click()
        check_wait(reopened, 'document.querySelector("#fmd-content iframe").contentDocument.activeElement.id === "fn-note"')
        check('saved HTML reopens offline with one fresh search UI, preserved source/profile and functioning navigation')
        reopened.close()

        legacy = open_page(older)
        legacy.locator('#btn-document-lab').click()
        assert legacy.locator('#btn-lab-search').is_hidden()
        assert legacy.locator('#btn-lab-stats').is_enabled()
        assert legacy.evaluate('''() => {try {window.__fmdNativeRuntime.analyzeDocument('search', 'content');}
          catch (error) {return error.code;}}''') == 'UNSUPPORTED_WASM_PACKAGE'
        check('older bindings retain existing reports and explicitly refuse unsupported full search')
        legacy.close()
        assert not requests, requests
        assert not errors, errors
        check('entire workflow makes no HTTP(S) requests and has no uncaught page errors')
        browser.close()
    (directory / 'evidence.json').write_text(json.dumps({'checks': checks, 'requests': requests,
        'errors': errors, 'transport': args.transport, 'native': 'explicit ABI fixture, not rebuilt WASM'}, indent=2))
    print(f'Artifacts: {directory}', flush=True)


if __name__ == '__main__':
    main()
