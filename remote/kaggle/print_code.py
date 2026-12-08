"""Builds and shows the Nart connection code (format: connection-code.md).

The Kaggle notebook writes a copy of this file next to itself and imports it.
A test keeps that copy identical to this one, so there is one source of truth.

Nothing here talks to the network or writes the key to disk.
"""

import base64
import html
import ipaddress
import json
import os
import re
import time
from urllib.parse import urlsplit

SESSION_LIMIT_HOURS = 12
CLEAR_AFTER_SECONDS = 600
MAX_CODE_BYTES = 2048

_KEY_CHARS = re.compile(r"[A-Za-z0-9\-_.~]+")
_DOMAIN = re.compile(r"[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*")
_PRIVATE_NETS = [
    ipaddress.ip_network(n)
    for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16")
]
_LOOPBACK_NET = ipaddress.ip_network("127.0.0.0/8")


class CodeError(ValueError):
    """The key or address breaks a rule in connection-code.md.

    `reason` is one of the names used there: short-key, bad-key, not-web,
    http-public, address-extras, bad-host, too-long.
    """

    def __init__(self, reason: str, message: str):
        super().__init__(message)
        self.reason = reason


def check_key(key: str) -> None:
    if not isinstance(key, str) or len(key) < 32:
        raise CodeError("short-key", "The key must be at least 32 characters.")
    if len(key) > 256 or not _KEY_CHARS.fullmatch(key):
        raise CodeError(
            "bad-key", "The key may only use letters, digits and - _ . ~ and be at most 256 long."
        )


def check_address(url: str) -> None:
    if not isinstance(url, str) or not re.match(r"https?://", url, re.I):
        raise CodeError("not-web", "The address must start with https:// (or http:// on a home network).")
    if any(ord(c) <= 0x20 or ord(c) == 0x7F for c in url):
        raise CodeError("bad-host", "The address has a space or control character in it.")
    if "?" in url or "#" in url:
        raise CodeError("address-extras", "The address may not have a query or fragment.")
    parts = urlsplit(url)
    if "@" in parts.netloc:
        raise CodeError("address-extras", "The address may not have a user name or password.")
    if parts.path not in ("", "/"):
        raise CodeError("address-extras", "The address may not have a path.")
    try:
        port = parts.port
        host = parts.hostname
    except ValueError:
        raise CodeError("bad-host", "The address has a port that is not a number.") from None
    if port is not None and port == 0:
        raise CodeError("bad-host", "The address has port 0.")
    if not host:
        raise CodeError("bad-host", "The address has no host name.")

    ip = None
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        if not _DOMAIN.fullmatch(host):
            raise CodeError("bad-host", "The host name is not valid.") from None
    if ip is not None and ip.is_unspecified:
        raise CodeError("bad-host", "The host may not be 0.0.0.0 or [::].")

    if parts.scheme.lower() == "http" and not _plain_http_allowed(host, ip):
        raise CodeError(
            "http-public", "Plain http is only allowed on a home network or this computer."
        )


def _plain_http_allowed(host: str, ip) -> bool:
    if ip is None:
        return host == "localhost" or host.endswith(".local")
    if ip.version == 6:
        return ip == ipaddress.ip_address("::1")
    return ip in _LOOPBACK_NET or any(ip in net for net in _PRIVATE_NETS)


def format_code(url: str, key: str) -> str:
    """The one-line `nart1:` code for this address and key."""
    check_address(url)
    check_key(key)
    raw = json.dumps({"u": url, "k": key}, separators=(",", ":")).encode("utf-8")
    code = "nart1:" + base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")
    if len(code.encode("ascii")) > MAX_CODE_BYTES:
        raise CodeError("too-long", "The connection code would be longer than 2048 bytes.")
    return code


# --- time left and saved runs ---------------------------------------------

_IMPORTED_AT = time.time()


def kernel_started_at() -> float:
    """When this notebook's kernel started (Unix seconds).

    Kaggle's 12 hours run from the start of the session, which is when the
    kernel started unless you restarted it. Falls back to "now" where /proc is
    missing, which only happens off Kaggle.
    """
    try:
        with open("/proc/self/stat", encoding="ascii") as f:
            ticks = int(f.read().rsplit(")", 1)[1].split()[19])
        with open("/proc/stat", encoding="ascii") as f:
            boot = next(int(line.split()[1]) for line in f if line.startswith("btime"))
        return min(boot + ticks / os.sysconf("SC_CLK_TCK"), time.time())
    except (OSError, ValueError, IndexError, StopIteration, AttributeError):
        return _IMPORTED_AT


def seconds_left(started_at: float, now: float | None = None) -> int:
    now = time.time() if now is None else now
    return max(0, int(SESSION_LIMIT_HOURS * 3600 - (now - started_at)))


def duration_text(seconds: float) -> str:
    minutes_total = int(seconds // 60)
    if minutes_total <= 0:
        return "no time" if seconds <= 0 else "less than a minute"
    hours, minutes = divmod(minutes_total, 60)
    parts = []
    if hours:
        parts.append(f"{hours} hour{'s' if hours != 1 else ''}")
    if minutes:
        parts.append(f"{minutes} minute{'s' if minutes != 1 else ''}")
    return " ".join(parts)


def is_saved_run(env=None) -> bool:
    """True when Kaggle is running the notebook as a saved version.

    A saved run keeps every output, so the code must not be printed there.
    """
    env = os.environ if env is None else env
    return env.get("KAGGLE_KERNEL_RUN_TYPE", "").lower() == "batch"


# --- the live display ------------------------------------------------------


def _ipython_display(content: str, display_id: str) -> None:
    from IPython.display import HTML, display

    display(HTML(content), display_id=display_id)


def _ipython_update(content: str, display_id: str) -> None:
    from IPython.display import HTML, update_display

    update_display(HTML(content), display_id=display_id)


class CodeDisplay:
    """Shows the code once in the live output, then replaces it with a note.

    The replacement is what a later save keeps. A save made while the code is
    showing still holds it; the notebook and README say so.
    """

    def __init__(
        self,
        code: str,
        clear_after_s: float = CLEAR_AFTER_SECONDS,
        display=_ipython_display,
        update=_ipython_update,
        clock=time.monotonic,
    ):
        self._code = code
        self._clear_after = clear_after_s
        self._display = display
        self._update = update
        self._clock = clock
        self._id = "nart-connection-code-" + base64.urlsafe_b64encode(os.urandom(6)).decode()
        self._shown_at: float | None = None
        self._cleared = False

    def show(self) -> None:
        if self._shown_at is not None:
            raise RuntimeError("The code is shown once. Run the notebook again for a new one.")
        self._shown_at = self._clock()
        wait = duration_text(self._clear_after)
        body = (
            '<div style="font-family:sans-serif;max-width:60em">'
            "<p><b>Your connection code</b>. Paste it into Nart (Settings, Advanced).</p>"
            '<pre style="white-space:pre-wrap;word-break:break-all;user-select:all;'
            'border:1px solid #888;padding:.6em">'
            f"{html.escape(self._code)}</pre>"
            "<p>It works like a password for this engine. Do not save, share or publish "
            "this notebook while it is on screen.</p>"
            f"<p>This box clears itself in {wait}, so a save made after that will not "
            "hold the code. A save made before that will.</p>"
            "</div>"
        )
        self._display(body, self._id)

    def clear(self) -> None:
        if self._shown_at is None or self._cleared:
            return
        self._cleared = True
        self._update(
            '<div style="font-family:sans-serif"><p>The connection code was cleared from '
            "this screen. If you did not copy it, press Stop and run all the cells again "
            "for a new one.</p></div>",
            self._id,
        )

    def clear_if_due(self) -> bool:
        """Clear once the wait is over. True when the code is gone."""
        if self._shown_at is not None and self._clock() - self._shown_at >= self._clear_after:
            self.clear()
        return self._cleared

    def wait_then_clear(self, sleep=time.sleep) -> None:
        """Block for the full wait, then clear, even if interrupted."""
        try:
            remaining = float(self._clear_after)
            while remaining > 0:
                step = min(30.0, remaining)
                sleep(step)
                remaining -= step
        finally:
            self.clear()


# --- does the tunnel stream? ------------------------------------------------
#
# Cloudflare says quick tunnels do not support server-sent events, and Nart
# always streams. The notebook asks for a short streamed reply through the
# tunnel and times the pieces. The rule is deliberately simple:
#
#   streaming works  =  at least MIN_PIECES pieces of text came back, and the
#                       gap between the first and the last piece is at least
#                       a quarter of the whole wait, counted from the moment
#                       the request was sent (not from when the headers came).
#
# A buffered tunnel sends everything at the end, so the gap is close to zero.
# A working stream sends pieces as they are made, so the first one arrives
# early and the gap is most of the wait, even for a fast model.

MIN_PIECES = 5
MIN_SPREAD_SHARE = 0.25


def chunk_has_text(line: bytes) -> bool:
    """True for a streamed line that carries some of the reply's text."""
    line = line.strip()
    if not line.startswith(b"data:"):
        return False
    body = line[5:].strip()
    if not body or body == b"[DONE]":
        return False
    try:
        choices = json.loads(body).get("choices") or []
        delta = choices[0].get("delta") or {}
    except (ValueError, AttributeError, IndexError):
        return False
    return bool(delta.get("content") or delta.get("reasoning_content"))


def collect_arrivals(lines, clock=time.monotonic, start=None):
    """Read streamed lines as they come. Returns (arrival seconds of each text piece, total wait).

    Pass `start`, the clock reading taken just before the request was sent, so
    the times count from the request. A hop that holds the response headers
    until the whole reply is ready would otherwise look like a stream.
    """
    if start is None:
        start = clock()
    arrivals = []
    for line in lines:
        if chunk_has_text(line):
            arrivals.append(clock() - start)
    return arrivals, clock() - start


class StreamVerdict:
    def __init__(self, streaming: bool, message: str):
        self.streaming = streaming
        self.message = message


def judge_streaming(arrivals, total: float) -> StreamVerdict:
    n = len(arrivals)
    if n < MIN_PIECES:
        return StreamVerdict(
            False,
            f"WARNING: could not tell if replies stream through the tunnel (only {n} pieces came back). "
            "Replies will probably still work, but they might appear all at once.",
        )
    gap = arrivals[-1] - arrivals[0]
    if total > 0 and gap >= MIN_SPREAD_SHARE * total:
        return StreamVerdict(
            True,
            f"Streaming looks fine: {n} pieces arrived over {gap:.1f} seconds, spread through the reply.",
        )
    return StreamVerdict(
        False,
        "WARNING: the tunnel looks like it holds replies back. "
        f"{n} pieces arrived together at the end instead of one by one. "
        "Cloudflare says quick tunnels do not support streaming. "
        "Replies will still arrive, but they may appear all at once, and a long reply may look stuck. "
        "Nart gives up on a silent wait after about 120 seconds, so a very long reply could be cut off. "
        "Ask for short replies, or use the engine from another computer without this tunnel.",
    )
