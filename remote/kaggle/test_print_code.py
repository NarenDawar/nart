"""Tests for print_code.py, against the shared spec in connection-code.md.

Task 10's Rust parser reads the same example blocks, so both sides are held to
one definition. Run from the repository root: python -m pytest remote/kaggle
"""

import base64
import json
import re
import secrets
import time
from pathlib import Path

import pytest

import print_code
from print_code import CodeError, format_code

SPEC = Path(__file__).with_name("connection-code.md").read_text(encoding="utf-8")


def block(name: str) -> list[list[str]]:
    """Lines of a fenced example block, split on ' | ', comments dropped."""
    m = re.search(r"```" + name + r"\n(.*?)```", SPEC, re.S)
    assert m, f"no {name} block in connection-code.md"
    rows = [ln for ln in m.group(1).splitlines() if ln.strip() and not ln.startswith("#")]
    return [[part.strip() for part in ln.split(" | ")] for ln in rows]


def payload(code: str) -> bytes:
    body = code.removeprefix("nart1:")
    return base64.urlsafe_b64decode(body + "=" * (-len(body) % 4))


def canonical(u: str, k: str) -> str:
    raw = json.dumps({"u": u, "k": k}, separators=(",", ":")).encode()
    return "nart1:" + base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


def test_matches_spec_examples():
    valid = block("nart-valid")
    assert len(valid) >= 7
    checked = 0
    for code, address, key, _warning in valid:
        obj = json.loads(payload(code))
        u, k = obj["u"], obj["k"]
        assert k == key
        assert u.rstrip("/") + "/" == address
        # Whatever the member order or spacing, the printer must produce a
        # code that decodes to the same address and key.
        again = format_code(u, k)
        assert json.loads(payload(again)) == {"u": u, "k": k}
        if canonical(u, k) == code:
            # The printer's own form: byte for byte the documented example.
            assert again == code
            checked += 1
    assert checked >= 6


REASONS_THE_PRINTER_CHECKS = {
    "short-key",
    "bad-key",
    "not-web",
    "http-public",
    "address-extras",
    "bad-host",
}


def test_rejects_spec_invalid_examples():
    tested = 0
    for code, reason in block("nart-invalid"):
        if reason not in REASONS_THE_PRINTER_CHECKS:
            continue  # prefix, encoding and JSON shape belong to the parser
        obj = json.loads(payload(code))
        with pytest.raises(CodeError) as err:
            format_code(obj["u"], obj["k"])
        assert err.value.reason == reason, (code, reason)
        tested += 1
    assert tested >= 15


KEY = "kq3Zr8VtN0pXw2Lm7HcY5sDf9GbJ1uEaTo4Ri6WxQzA"
URL = "https://quiet-river-1234.trycloudflare.com"


def test_notebook_key_shape_is_accepted():
    for _ in range(50):
        key = secrets.token_urlsafe(32)
        assert len(key) == 43
        assert format_code(URL, key).startswith("nart1:")


@pytest.mark.parametrize("length,ok", [(31, False), (32, True), (256, True), (257, False)])
def test_key_length_bounds(length, ok):
    key = "a" * length
    if ok:
        format_code(URL, key)
    else:
        with pytest.raises(CodeError) as err:
            format_code(URL, key)
        assert err.value.reason == ("short-key" if length < 32 else "bad-key")


@pytest.mark.parametrize("ch", ["-", "_", ".", "~"])
def test_key_allows_documented_punctuation(ch):
    format_code(URL, "a" * 31 + ch)


@pytest.mark.parametrize("ch", ["+", "/", "=", " ", "\n", "é", '"', "\\", ":"])
def test_key_refuses_other_characters(ch):
    with pytest.raises(CodeError) as err:
        format_code(URL, "a" * 31 + ch)
    assert err.value.reason == "bad-key"


@pytest.mark.parametrize(
    "url,reason",
    [
        ("http://quiet-river-1234.trycloudflare.com", "http-public"),
        ("http://8.8.8.8:8080", "http-public"),
        ("http://100.64.0.1", "http-public"),
        ("http://[fd00::1]:8080", "http-public"),
        ("http://[::ffff:10.0.0.1]", "http-public"),
        ("http://foo.localhost:8080", "http-public"),
        ("ftp://192.168.1.20", "not-web"),
        ("not a url", "not-web"),
        ("javascript:alert(1)", "not-web"),
        ("", "not-web"),
        ("https://u:p@a.example.com", "address-extras"),
        ("https://a.example.com/v1", "address-extras"),
        ("https://a.example.com/?k=1", "address-extras"),
        ("https://a.example.com/#x", "address-extras"),
        ("https://a.example.com?", "address-extras"),
        ("https://", "bad-host"),
        ("https://0.0.0.0:8080", "bad-host"),
        ("https://[::]", "bad-host"),
        ("https://a.example.com:99999", "bad-host"),
        ("https://a b.example.com", "bad-host"),
    ],
)
def test_address_rules(url, reason):
    with pytest.raises(CodeError) as err:
        format_code(url, KEY)
    assert err.value.reason == reason


@pytest.mark.parametrize(
    "url",
    [
        "https://a.example.com",
        "https://a.example.com/",
        "https://gpu.example.net:8443",
        "https://[2001:db8::7]:8443/",
        "https://10.0.0.1",
        "http://10.0.0.1:8080",
        "http://172.16.5.4",
        "http://172.31.255.254",
        "http://192.168.1.20:8080/",
        "http://169.254.10.10",
        "http://gpu-box.local:8080",
        "http://127.0.0.1:8080",
        "http://localhost:8080",
        "http://[::1]:8080",
    ],
)
def test_address_rules_allow_documented_forms(url):
    code = format_code(url, KEY)
    assert json.loads(payload(code))["u"] == url


@pytest.mark.parametrize("url", ["http://172.15.0.1", "http://172.32.0.1", "http://192.169.0.1"])
def test_private_ranges_have_exact_edges(url):
    with pytest.raises(CodeError) as err:
        format_code(url, KEY)
    assert err.value.reason == "http-public"


def test_code_over_2048_bytes_is_refused():
    with pytest.raises(CodeError) as err:
        format_code("https://" + "a." * 1100 + "com", KEY)
    assert err.value.reason == "too-long"


def test_surrounding_whitespace_on_inputs_is_not_silently_accepted():
    with pytest.raises(CodeError):
        format_code(URL, KEY + "\n")


# --- the live display ------------------------------------------------------


class FakeScreen:
    def __init__(self):
        self.shown: list[tuple[str, str]] = []
        self.updated: list[tuple[str, str]] = []

    def display(self, html, display_id):
        self.shown.append((display_id, html))

    def update(self, html, display_id):
        self.updated.append((display_id, html))


def test_show_code_prints_once_with_a_clear_note_then_clears():
    screen = FakeScreen()
    code = format_code(URL, KEY)
    shown = print_code.CodeDisplay(code, clear_after_s=600, display=screen.display, update=screen.update)
    shown.show()
    assert len(screen.shown) == 1
    _id, html = screen.shown[0]
    assert code in html
    assert "10 minutes" in html  # the plain clear-on-save note
    assert "save" in html.lower()
    assert screen.updated == []

    shown.clear()
    assert len(screen.updated) == 1
    _id2, cleared = screen.updated[0]
    assert _id2 == _id
    assert code not in cleared
    assert KEY not in cleared
    shown.clear()  # clearing twice does nothing more
    assert len(screen.updated) == 1


def test_show_code_refuses_to_print_twice():
    screen = FakeScreen()
    shown = print_code.CodeDisplay("nart1:x", display=screen.display, update=screen.update)
    shown.show()
    with pytest.raises(RuntimeError):
        shown.show()


def test_wait_then_clear_waits_the_full_time(monkeypatch):
    screen = FakeScreen()
    slept: list[float] = []
    shown = print_code.CodeDisplay(
        "nart1:x", clear_after_s=125, display=screen.display, update=screen.update
    )
    shown.show()
    shown.wait_then_clear(sleep=slept.append)
    assert sum(slept) == pytest.approx(125)
    assert len(screen.updated) == 1


def test_cleared_html_survives_an_interrupted_wait():
    screen = FakeScreen()
    shown = print_code.CodeDisplay(
        "nart1:x", clear_after_s=60, display=screen.display, update=screen.update
    )
    shown.show()

    def boom(_seconds):
        raise KeyboardInterrupt

    with pytest.raises(KeyboardInterrupt):
        shown.wait_then_clear(sleep=boom)
    assert len(screen.updated) == 1  # still cleared


def test_html_escapes_the_code():
    screen = FakeScreen()
    shown = print_code.CodeDisplay("<b>&", display=screen.display, update=screen.update)
    shown.show()
    assert "<b>&" not in screen.shown[0][1]
    assert "&lt;b&gt;&amp;" in screen.shown[0][1]


# --- time left and saved runs ---------------------------------------------


def test_time_left_counts_down_from_twelve_hours():
    assert print_code.seconds_left(started_at=1000.0, now=1000.0) == 12 * 3600
    assert print_code.seconds_left(started_at=1000.0, now=1000.0 + 3600) == 11 * 3600
    assert print_code.seconds_left(started_at=1000.0, now=1000.0 + 13 * 3600) == 0


def test_duration_text_is_plain():
    assert print_code.duration_text(12 * 3600) == "12 hours"
    assert print_code.duration_text(11 * 3600 + 5 * 60) == "11 hours 5 minutes"
    assert print_code.duration_text(3600) == "1 hour"
    assert print_code.duration_text(65 * 60) == "1 hour 5 minutes"
    assert print_code.duration_text(59 * 60) == "59 minutes"
    assert print_code.duration_text(60) == "1 minute"
    assert print_code.duration_text(20) == "less than a minute"
    assert print_code.duration_text(0) == "no time"


def test_kernel_start_time_is_in_the_past():
    started = print_code.kernel_started_at()
    assert time.time() - 3 * 86400 < started <= time.time()


@pytest.mark.parametrize(
    "env,saved",
    [({}, False), ({"KAGGLE_KERNEL_RUN_TYPE": "Interactive"}, False), ({"KAGGLE_KERNEL_RUN_TYPE": "Batch"}, True)],
)
def test_saved_run_is_detected_from_the_kaggle_run_type(env, saved):
    assert print_code.is_saved_run(env) is saved


def test_clear_if_due_only_clears_after_the_wait():
    screen = FakeScreen()
    now = [100.0]
    shown = print_code.CodeDisplay(
        "nart1:x",
        clear_after_s=600,
        display=screen.display,
        update=screen.update,
        clock=lambda: now[0],
    )
    assert shown.clear_if_due() is False  # not shown yet
    shown.show()
    now[0] = 699.0
    assert shown.clear_if_due() is False
    assert screen.updated == []
    now[0] = 700.0
    assert shown.clear_if_due() is True
    assert len(screen.updated) == 1
