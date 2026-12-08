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


# --- the streaming probe ---------------------------------------------------


def sse(text: str, field: str = "content") -> bytes:
    return b"data: " + json.dumps({"choices": [{"delta": {field: text}}]}).encode() + b"\n"


@pytest.mark.parametrize(
    "line,expected",
    [
        (sse("1"), True),
        (sse("hmm", field="reasoning_content"), True),
        (sse(""), False),
        (b'data: {"choices":[{"delta":{"role":"assistant"}}]}\n', False),
        (b"data: [DONE]\n", False),
        (b": keep-alive\n", False),
        (b"\n", False),
        (b"data: not json\n", False),
        (b'data: {"choices":[]}\n', False),
    ],
)
def test_only_pieces_with_text_count(line, expected):
    assert print_code.chunk_has_text(line) is expected


def test_collect_arrivals_records_when_each_text_piece_came():
    now = [10.0]
    script = [(0.4, sse("a")), (0.1, b"\n"), (0.5, sse("b")), (0.5, b"data: [DONE]\n")]

    def lines():
        for step, line in script:
            now[0] += step
            yield line

    arrivals, total = print_code.collect_arrivals(lines(), clock=lambda: now[0])
    assert arrivals == pytest.approx([0.4, 1.0])
    assert total == pytest.approx(1.5)


def spread(n, first, last):
    return [first + (last - first) * i / (n - 1) for i in range(n)]


def test_pieces_spread_over_the_reply_mean_streaming_works():
    verdict = print_code.judge_streaming(spread(60, 0.4, 3.0), 3.0)
    assert verdict.streaming is True
    assert "looks fine" in verdict.message


def test_a_fast_stream_is_not_called_buffered():
    # 60 pieces in about half a second after a short wait is still streaming.
    assert print_code.judge_streaming(spread(60, 0.3, 0.9), 0.9).streaming is True


def test_pieces_that_all_arrive_at_the_end_mean_buffered():
    verdict = print_code.judge_streaming(spread(60, 4.00, 4.05), 4.05)
    assert verdict.streaming is False
    assert "all at once" in verdict.message
    assert "120 seconds" in verdict.message
    assert "do not support" in verdict.message


def test_too_few_pieces_cannot_be_judged():
    verdict = print_code.judge_streaming([0.2, 0.9], 1.0)
    assert verdict.streaming is False
    assert "could not tell" in verdict.message.lower()
    assert print_code.judge_streaming([], 1.0).streaming is False


def test_stream_messages_are_plain_and_hold_no_key():
    for arrivals, total in ([spread(60, 0.4, 3.0), 3.0], [spread(60, 4.0, 4.05), 4.05], [[], 0.0]):
        text = print_code.judge_streaming(arrivals, total).message
        assert "—" not in text
        assert KEY not in text


def test_wait_is_measured_from_the_request_not_from_the_headers():
    # A buffering hop can hold the response headers until the whole body is
    # ready. The clock below reads 4.0 s when the first line is read (the
    # request went out at 0.0), and the 60 pieces then arrive within 50 ms.
    now = [4.0]

    def lines():
        for _ in range(60):
            now[0] += 0.05 / 59
            yield sse("x")
        yield b"data: [DONE]\n"

    arrivals, total = print_code.collect_arrivals(lines(), clock=lambda: now[0], start=0.0)
    assert arrivals[0] == pytest.approx(4.0, abs=0.01)
    assert total == pytest.approx(4.05, abs=0.01)
    verdict = print_code.judge_streaming(arrivals, total)
    assert verdict.streaming is False
    assert "all at once" in verdict.message


def test_same_pieces_read_from_the_headers_would_have_passed_wrongly():
    # Documents why the start matters: without it the same buffered reply
    # looks like it streamed.
    now = [4.0]

    def lines():
        for _ in range(60):
            now[0] += 0.05 / 59
            yield sse("x")

    arrivals, total = print_code.collect_arrivals(lines(), clock=lambda: now[0])
    assert print_code.judge_streaming(arrivals, total).streaming is True


def test_a_real_stream_still_passes_when_measured_from_the_request():
    now = [0.6]  # request out at 0.0; headers and the first piece at 0.6 s

    def lines():
        for _ in range(60):
            yield sse("x")
            now[0] += 0.05

    arrivals, total = print_code.collect_arrivals(lines(), clock=lambda: now[0], start=0.0)
    assert arrivals[0] == pytest.approx(0.6)
    assert print_code.judge_streaming(arrivals, total).streaming is True
