"""Run from the repository root with Playwright and a Linux release build."""
from contextlib import contextmanager
import base64
import os
from pathlib import Path
import signal
import subprocess
import tempfile

from playwright.sync_api import sync_playwright


@contextmanager
def serve(browser, *args):
    with tempfile.TemporaryDirectory() as root:
        env = dict(os.environ, STAMPSORT_CONFIG=root, STAMPSORT_DATA=root)
        binary = Path(os.getenv("CARGO_TARGET_DIR", "target")) / "release/stampsort"
        proc = subprocess.Popen([binary, *args], stdout=subprocess.PIPE, text=True, env=env)
        context = browser.new_context()
        try:
            url = proc.stdout.readline().strip().split()[-1]
            page = context.new_page()
            page.set_default_timeout(12000)
            page.goto(url)
            yield page, context.request
        finally:
            context.close()
            proc.send_signal(signal.SIGINT)
            proc.wait(8)


def check_layout(page, widths):
    for w, h in widths:
        page.set_viewport_size(dict(width=w, height=h))
        assert not page.evaluate("""() => [...document.querySelectorAll(
            'body, .workspace, .panel, .toolbar, .set-row, #upload, .opts, .top'
        )].some(el => el.clientWidth && el.scrollWidth > el.clientWidth + 2)"""), (w, h)


img = Path("tests/strip.png").resolve()
errors = []
with sync_playwright() as pw:
    browser = pw.chromium.launch(executable_path=os.getenv("CHROME_BIN"))
    with serve(browser, 'gui','--no-open') as (page,req):
        page.on('pageerror',lambda e: errors.append(str(e)))
        page.wait_for_selector('#engine')
        assert not page.locator('#updBanner').is_visible()
        page.wait_for_function('document.querySelector(".prints").naturalWidth > 0')
        page.locator('#setBtn').click()
        for i in [1,2,3,4,0]:
            page.locator('#settingsNav button').nth(i).click()
            assert page.locator('.set-body section:visible').count() == 1
        page.get_by_role('button', name='更新', exact=True).click()
        assert page.locator('#updateSource option').count() == 6
        page.select_option('#updateSource', 'custom')
        page.fill('#proxyList', 'http://example.org')
        page.click('#applyProxy')
        page.wait_for_function("document.querySelector('#proxyResult').textContent.includes('HTTPS')")
        page.fill('#proxyList', 'https://example.org/\nhttps://example.net')
        page.click('#applyProxy')
        page.wait_for_function("document.querySelector('#proxyResult').textContent === '已保存'")
        settings = req.get(page.url+'api/state').json()['settings']
        assert settings['updateSource'] == 'custom' and len(settings['updateProxies'].splitlines()) == 2
        with page.expect_response('**/api/settings'):
            page.select_option('#updateSource', 'auto')
        assert not page.locator('#customProxy').is_visible()
        page.keyboard.press('Escape')
        req.post(page.url+'api/add/paths',data={'paths':[str(img),str(Path("assets/web/icon-192.png").resolve())]})
        page.wait_for_selector('.card.bad')
        page.wait_for_selector('.card:not(.bad):not(.pending)')
        check_layout(page, [(390, 844), (820, 640), (2560, 1440), (1180, 800)])
        page.keyboard.press('Control+f')
        page.keyboard.type('2017-06')
        assert page.locator('.card').count() == 1
        page.locator('#viewToggle').click()
        assert page.locator('.list-view .card').count() == 1
        page.locator('.card').click()
        page.locator('#zoomIn').click()
        assert page.locator('#zoomFit').inner_text()=='150%'
        page.locator('#zoomFit').click()
        assert page.locator('#zoomFit').inner_text()=='适应'
        page.keyboard.press('Escape')
        page.locator('#reviewNow').click()
        assert page.locator('#vName').inner_text()=='icon-192.png'
        print('desktop controls passed')
    with serve(browser, 'gui', '--no-open') as (page, req):
        page.on('pageerror', lambda e: errors.append(str(e)))
        page.wait_for_function('typeof snapshotDT === "function"')
        assert not page.locator('#debugStatus').is_visible()
        page.locator('#setBtn').click()
        page.get_by_role('button', name='诊断', exact=True).click()
        page.locator('#diagBtn2').click()
        assert '未检测到拖放' in page.locator('#diagHint').inner_text()
        page.keyboard.press('Escape')
        page.locator('label:has(#debugMode)').click()
        page.keyboard.press('Escape')
        page.evaluate("""() => {
            window.dispatchEvent(new DragEvent("dragenter"));
            window.dispatchEvent(new DragEvent("dragleave"));
        }""")
        page.locator('#debugStatus').click()
        assert '未收到松手事件' in page.locator('#diagText').inner_text()
        page.locator('#diagClear').click()
        assert '尚未收到' in page.locator('#diagText').inner_text()
        page.keyboard.press('Escape')
        images = [base64.b64encode(p.read_bytes()).decode() for p in
                  (img, Path("assets/web/icon-192.png"))]
        page.evaluate("""images => {
            const dt = new DataTransfer();
            dt.setData("text/plain", "private chat text");
            for (const data of images) {
                const bytes = Uint8Array.from(atob(data), c => c.charCodeAt(0));
                dt.items.add(new File([bytes], "same.png", {type:"image/png"}));
            }
            dt.items.add(new File([dt.files[0]], "clipboard", {type:"image/png"}));
            dt.items.add(new File(["message"], "chat.txt"));
            window.dispatchEvent(new DragEvent("drop", {dataTransfer: dt, cancelable: true}));
        }""", images)
        page.wait_for_selector('.card.bad')
        page.wait_for_selector('.card:not(.bad):not(.pending)')
        assert page.locator('.card').count() == 3
        page.wait_for_function('diags.at(-1)?.added === 3')
        diag = page.evaluate('JSON.stringify(diags)')
        assert 'private chat text' not in diag and 'same.png' not in diag
        with page.expect_response('**/api/add/urls') as response:
            page.evaluate("""uri => {
                const dt = new DataTransfer();
                dt.items.add(new File(["message"], "chat.txt"));
                dt.setData("text/html", '<img src="' + uri + '">');
                window.dispatchEvent(new DragEvent("drop", {dataTransfer: dt}));
            }""", img.as_uri())
        assert response.value.json()['added'] == 1
        page.wait_for_function('diags.at(-1)?.added === 1')
        page.locator('#debugStatus').click()
        report = page.locator('#diagText').inner_text()
        assert '已加入 3 张' in report and 'text/html' in report and ' ms' in report
        assert 'same.png' not in report and 'private chat' not in report and img.as_uri() not in report
        page.context.grant_permissions(['clipboard-read', 'clipboard-write'])
        page.locator('#diagCopy').click()
        page.wait_for_function("document.querySelector('#diagCopy').textContent === '已复制'")
        assert page.evaluate('navigator.clipboard.readText()') == report
        page.keyboard.press('Escape')
        page.route("**/api/add/upload", lambda route: route.fulfill(status=413, body='private error'))
        page.evaluate("""() => {
            const dt = new DataTransfer();
            dt.items.add(new File(["x"], "private.png", {type:"image/png"}));
            window.dispatchEvent(new DragEvent("drop", {dataTransfer: dt}));
        }""")
        page.wait_for_function('diags.at(-1)?.status === 413')
        page.locator('#debugStatus').click()
        report = page.locator('#diagText').inner_text()
        assert '导入失败' in report and 'HTTP 413' in report and 'private' not in report
        page.keyboard.press('Escape')
        page.evaluate("""() => {
            const dt = new DataTransfer();
            dt.setData("text/plain", "private chat text");
            document.dispatchEvent(new ClipboardEvent("paste", {clipboardData: dt}));
        }""")
        page.wait_for_function('diags.at(-1)?.stage === "未找到可导入的图片"')
        page.reload()
        page.wait_for_function('typeof snapshotDT === "function"')
        assert not page.locator('#debugMode').is_checked()
        print('desktop mixed chat drops and diagnostics passed')
    with serve(browser, 'web','--addr','127.0.0.1:0','--password','ui-smoke') as (page,req):
        check_layout(page, [(375, 812)])
        page.on('pageerror',lambda e: errors.append(str(e)))
        page.locator('#pw').fill('ui-smoke')
        page.locator('#pw').press('Enter')
        page.wait_for_selector('#upload:not(.hidden)')
        page.evaluate("addFiles(Array.from({length:101},(_,i)=>new File(['test'], i + '.png')))")
        page.get_by_text('下一页',exact=True).click()
        page.get_by_text('移除',exact=True).first.click()
        assert page.locator('#queue div').count() == 100
        page.locator('#clearFiles').click()
        assert page.locator('#start').is_disabled()
        check_layout(page, [(1180, 800), (375, 812)])
        page.set_input_files('#pickImg',[str(img),'assets/web/icon-192.png'])
        page.locator('#start').click()
        page.wait_for_selector('#download:not(.hidden)')
        page.locator('#issuesOnly').check()
        assert page.locator('#list .item').count() == 1
        assert 'icon-192.png' in page.locator('#list').inner_text()
        print('web controls passed')
    assert not errors,errors
    browser.close()
