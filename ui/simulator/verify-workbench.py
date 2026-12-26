import json
import os
import re
import subprocess
import tempfile
from pathlib import Path
from playwright.sync_api import sync_playwright

REPO_ROOT = Path(__file__).resolve().parents[2]
TOKENS_DIR = REPO_ROOT / "ui" / "tokens"
SIM_HTML = REPO_ROOT / "ui" / "simulator" / "index.html"
EVAL_JSON = REPO_ROOT / "eval" / "vf_eval_25.json"

FORBIDDEN_UNSLOP = [
    r"\badditionally\b",
    r"\bcrucial\b",
    r"\bdelve\b",
    r"\benhance\b",
    r"\bfoster\b",
    r"\blandscape\b",
    r"\bpivotal\b",
    r"\bshowcase\b",
    r"\btestament\b",
    r"\bunderscore\b",
    r"\bvibrant\b",
    r"\bserves as\b",
    r"\bstands as\b",
    r"\bboasts\b",
    r"\bfeatures\b",
    r"\butilize\b",
    r"\bleverage\b",
    r"\bsubstrate\b",
    r"\bwedge\b",
    r"\bvector\b",
    r"\bnexus\b",
    r"\bprimitive\b",
    r"\bparadigm\b",
    r"\bratchet\b",
    r"\bnorth star\b",
    r"\bflywheel\b",
]


def assert_true(cond: bool, msg: str) -> None:
    if not cond:
        raise AssertionError(msg)


def verify_tokens() -> dict:
    required_files = [
        TOKENS_DIR / "voxflow-tokens.json",
        TOKENS_DIR / "voxflow-tokens.css",
        TOKENS_DIR / "gtk4-capsule.css",
        TOKENS_DIR / "apple-tokens.json",
        TOKENS_DIR / "win32-tokens.json",
    ]
    for f in required_files:
        assert_true(f.is_file() and f.stat().st_size > 100, f"Missing or empty token file: {f}")

    spec = json.loads((TOKENS_DIR / "voxflow-tokens.json").read_text(encoding="utf-8"))
    apple = json.loads((TOKENS_DIR / "apple-tokens.json").read_text(encoding="utf-8"))
    win32 = json.loads((TOKENS_DIR / "win32-tokens.json").read_text(encoding="utf-8"))
    css = (TOKENS_DIR / "voxflow-tokens.css").read_text(encoding="utf-8")
    gtk = (TOKENS_DIR / "gtk4-capsule.css").read_text(encoding="utf-8")

    expected_css_snippets = [
        "hsla(40, 14%, 97%, 0.78)",
        "hsla(220, 12%, 11%, 0.76)",
        "hsl(8, 84%, 55%)",
        "hsl(34, 90%, 50%)",
        "hsl(198, 78%, 44%)",
        "hsl(152, 62%, 38%)",
        "cubic-bezier(0.23, 1, 0.32, 1)",
        "--vf-dur-enter: 160ms;",
        "--vf-dur-exit: 120ms;",
        "--vf-polish-blur: 1.5px;",
        "prefers-color-scheme: dark",
        "prefers-reduced-transparency: reduce",
        "prefers-contrast: more",
        "prefers-reduced-motion: reduce",
        "tabular-nums",
    ]
    for snip in expected_css_snippets:
        assert_true(snip in css, f"Missing expected token snippet in voxflow-tokens.css: {snip}")

    assert_true("ease-in;" not in css, "Forbidden ease-in found in voxflow-tokens.css")
    assert_true("scale(0)" not in css, "Forbidden scale(0) found in voxflow-tokens.css")
    assert_true("/*" not in css and "/*" not in gtk, "Comments found in generated CSS token files")
    assert_true(apple["windowContract"]["canBecomeKey"] is False, "Apple NSPanel canBecomeKey must be False")
    assert_true("WS_EX_NOACTIVATE" in win32["windowContract"]["extendedStyles"], "Win32 must include WS_EX_NOACTIVATE")
    assert_true("@define-color vf_surface_hud_dark" in gtk, "GTK4 @define-color missing")

    return {"token_files": len(required_files), "version": spec["meta"]["version"]}


def verify_syntax_hygiene_and_self_contained() -> dict:
    html = SIM_HTML.read_text(encoding="utf-8")

    assert_true("<!--" not in html, "HTML comment found in ui/simulator/index.html")
    assert_true("/*" not in html, "Block comment found in ui/simulator/index.html")
    assert_true(not re.search(r"<script[^>]+src=", html, re.I), "External script CDN found")
    assert_true(not re.search(r"<link[^>]+stylesheet", html, re.I), "External stylesheet CDN found")

    m = re.search(r"<script>([\s\S]*?)</script>", html)
    assert_true(m is not None, "Missing inline <script> block")
    script_body = m.group(1)

    with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False, encoding="utf-8") as tf:
        tf.write(script_body)
        tmp_js = tf.name
    try:
        proc = subprocess.run(["node", "--check", tmp_js], capture_output=True, text=True)
        assert_true(proc.returncode == 0, f"node --check failed: {proc.stderr}")
    finally:
        os.unlink(tmp_js)

    for idx, line in enumerate(script_body.splitlines(), start=1):
        stripped = line.lstrip()
        assert_true(not stripped.startswith("//"), f"JS line comment on script line {idx}: {line}")

    eval_raw_json = json.dumps(
        json.loads(EVAL_JSON.read_text(encoding="utf-8")),
        separators=(",", ":"),
        ensure_ascii=False,
    )
    scrubbed_for_unslop = html.replace(eval_raw_json, "VF_EVAL_EMBEDDED_FIXTURE")
    scrubbed_for_unslop = scrubbed_for_unslop.replace("font-feature-settings", "CSS_FONT_TNUM_PROP")
    scrubbed_for_unslop = scrubbed_for_unslop.replace(r"\s+underscore\s+", "SPOKEN_ASCII_CHAR_RULE")

    for pat in FORBIDDEN_UNSLOP:
        hit = re.search(pat, scrubbed_for_unslop, re.I)
        assert_true(hit is None, f"Forbidden unslop vocabulary '{pat}' matched: {hit.group(0) if hit else ''}")

    return {"html_bytes": len(html.encode("utf-8")), "script_lines": len(script_body.splitlines())}


def verify_live_browser_dom_and_stress() -> dict:
    console_errors = []
    page_errors = []

    with sync_playwright() as p:
        browser = p.chromium.launch(
            executable_path="/usr/bin/google-chrome",
            headless=True,
            args=["--no-sandbox", "--disable-dev-shm-usage"],
        )
        page = browser.new_page(viewport={"width": 1440, "height": 960})
        page.on("pageerror", lambda err: page_errors.append(str(err)))
        page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)

        page.goto(f"file://{SIM_HTML}", wait_until="load")

        option_count = page.locator("#vf-eval-select option").count()
        assert_true(option_count == 25, f"Expected 25 VF-EVAL options, got {option_count}")

        eval_res = page.evaluate("window.__VOXFLOW_WORKBENCH__.verifyAll25EvalCasesSync()")
        assert_true(
            eval_res["passed"] == 25 and len(eval_res["failures"]) == 0,
            f"VF-EVAL 25-case check failed: {eval_res}",
        )

        page.click("#vf-tab-macos")
        page.focus("#vf-host-editor")
        page.click("#vf-act-tap-toggle")
        preedit_visible = page.locator("#vf-inline-preedit").is_visible()
        assert_true(preedit_visible, "macOS inline IME preedit span did not render during Capturing")

        page.click("#vf-act-tap-toggle")
        page.wait_for_timeout(140)
        state_after_commit = page.locator("#vf-state-tag").inner_text()
        assert_true(
            state_after_commit == "CommittedWatch",
            f"Expected CommittedWatch after polish commit, got {state_after_commit}",
        )
        editor_after_polish = page.locator("#vf-host-editor").inner_text()
        assert_true("4:00 PM?" in editor_after_polish, f"Expected polished VF-EVAL-01 commit, got {editor_after_polish}")

        page.click("#vf-act-undo")
        editor_stage1 = page.locator("#vf-host-editor").inner_text()
        assert_true(
            "wait no 4 pm" in editor_stage1,
            f"Undo Stage 1 did not restore raw ASR transcript: {editor_stage1}",
        )
        page.click("#vf-act-undo")
        editor_stage2 = page.locator("#vf-host-editor").inner_text()
        assert_true(
            "wait no 4 pm" not in editor_stage2 and "4:00 PM?" not in editor_stage2,
            f"Undo Stage 2 did not remove raw transcript: {editor_stage2}",
        )

        page.evaluate(
            """() => {
                const api = window.__VOXFLOW_WORKBENCH__;
                api.dispatchVoxEvent({
                    type: "TriggerDown",
                    at: performance.now(),
                    initialMode: "PushToTalk",
                    context: "ChatMessaging",
                    surrounding: { appName: "Slack", isSecureField: false, supportsInlinePreedit: true }
                });
                const sid = api.workbench.sessionStore.state.id;
                api.dispatchVoxEvent({ type: "AudioLevelUpdated", sessionId: sid, rmsDb: -18 });
                api.dispatchVoxEvent({ type: "PartialTranscriptReady", sessionId: sid, text: "deploy ncnn engine" });
                api.workbench.sessionStore.state = {
                    tag: "Polishing",
                    id: sid,
                    returnToHandsFree: false,
                    context: "ChatMessaging",
                    surrounding: { appName: "Slack", isSecureField: false, supportsInlinePreedit: true },
                    rawTranscript: "deploy ncnn engine"
                };
                api.dispatchVoxEvent({ type: "PolishCompleted", sessionId: sid, polishedText: "Deploy ncnn engine" });
            }"""
        )
        page.wait_for_timeout(30)
        learned = page.evaluate("window.__VOXFLOW_WORKBENCH__.handleSimulatedPostCommitEdit('Deploy Tencent-ncnn engine')")
        assert_true(
            learned is not None and learned["canonical"] == "Tencent-ncnn",
            f"15s post-commit edit learner failed: {learned}",
        )

        page.click("#vf-tab-linux")
        assert_true(page.locator("#vf-os-viewport").get_attribute("data-platform") == "linux", "Linux viewport not active")
        page.click("#vf-opt-linux-gnome")
        page.click("#vf-act-tap-toggle")
        assert_true(page.locator("#vf-ibus-inline-popup").is_visible(), "GNOME IBus inline popup did not appear")
        assert_true(
            page.locator("#vf-floating-capsule").get_attribute("data-hidden") == "true",
            "GNOME Mutter guard failed to suppress standalone floating capsule",
        )
        page.click("#vf-act-esc")

        page.click("#vf-tab-windows")
        assert_true(page.locator(".vf-win-taskbar").is_visible(), "Windows 11 taskbar missing")

        page.click("#vf-tab-ios")
        voicebar_h_idle = page.locator("#vf-ios-voicebar").evaluate("el => el.offsetHeight")
        keygrid_top_idle = page.locator("#vf-ios-keygrid").evaluate(
            "el => el.getBoundingClientRect().top - document.getElementById('vf-iphone-frame').getBoundingClientRect().top"
        )
        assert_true(voicebar_h_idle == 44, f"iOS Voice Bar height must be 44px, got {voicebar_h_idle}")

        page.click("#vf-act-tap-toggle")
        voicebar_h_rec = page.locator("#vf-ios-voicebar").evaluate("el => el.offsetHeight")
        keygrid_top_rec = page.locator("#vf-ios-keygrid").evaluate(
            "el => el.getBoundingClientRect().top - document.getElementById('vf-iphone-frame').getBoundingClientRect().top"
        )
        keygrid_jump = abs(keygrid_top_rec - keygrid_top_idle)
        assert_true(voicebar_h_rec == 44, f"iOS Voice Bar changed height during recording: {voicebar_h_rec}")
        assert_true(keygrid_jump < 0.5, f"iOS keyboard key grid shifted vertically by {keygrid_jump}px!")
        page.click("#vf-act-esc")

        page.click("#vf-dynamic-island")
        assert_true(
            page.locator("#vf-dynamic-island").get_attribute("data-expanded") == "true",
            "Dynamic Island failed to expand",
        )
        page.click("#vf-di-pause-btn")
        assert_true("Paused" in page.locator("#vf-dynamic-island").inner_text(), "Dynamic Island Pause failed")
        page.click("#vf-di-end-btn")

        page.click("#vf-ios-lang-btn")
        for letter in ["N", "I", "H", "A", "O", "SPACE"]:
            page.click(f'#vf-ios-keygrid .vf-ios-key[data-key="{letter}"]')
        ios_text = page.locator("#vf-host-editor").inner_text()
        assert_true("你好" in ios_text, f"iOS Pinyin typing failed to commit '你好': {ios_text}")

        stress_summary = page.evaluate("window.__VOXFLOW_WORKBENCH__.runAll14BreakUiCases()")
        assert_true(
            stress_summary["passCount"] == 14,
            f"Expected 14/14 break-ui cases to pass, got: {json.dumps(stress_summary, indent=2)}",
        )

        page.click("#vf-btn-theme")
        light_hud = page.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--vf-surface-hud').trim()")
        assert_true(
            "249, 248, 246" in light_hud or "97%" in light_hud,
            f"Light theme --vf-surface-hud mismatch: {light_hud}",
        )
        page.click("#vf-btn-transparency")
        blur_val = page.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--vf-backdrop-blur').trim()")
        assert_true(blur_val == "none", f"Reduced transparency --vf-backdrop-blur should be 'none', got {blur_val}")
        page.click("#vf-btn-motion")
        morph_val = page.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--vf-dur-morph').trim()")
        assert_true(morph_val == "0ms", f"Reduced motion --vf-dur-morph should be '0ms', got {morph_val}")

        assert_true(len(page_errors) == 0, f"Uncaught page errors: {page_errors}")
        assert_true(len(console_errors) == 0, f"Console errors: {console_errors}")

        browser.close()

    return {
        "vf_eval_presets": option_count,
        "vf_eval_passed": eval_res["passed"],
        "break_ui_passed": stress_summary["passCount"],
        "ios_voicebar_height_px": voicebar_h_rec,
        "ios_keygrid_vertical_shift_px": round(keygrid_jump, 3),
        "page_errors": len(page_errors),
        "console_errors": len(console_errors),
    }


def main() -> None:
    tok_stats = verify_tokens()
    syn_stats = verify_syntax_hygiene_and_self_contained()
    dom_stats = verify_live_browser_dom_and_stress()
    summary = {
        "status": "ALL_CHECKS_PASSED",
        "tokens": tok_stats,
        "static_hygiene": syn_stats,
        "chromium_e2e": dom_stats,
    }
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
