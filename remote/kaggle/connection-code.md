# Nart connection code, version 1

The remote-engine notebook prints one line, the **connection code**, and the
user pastes it into Nart. This file is the single definition of that line.
The app's parser (`src-tauri/src/engine/remote_code.rs`) and the notebook's
printer test (Task 12) both read the examples below, so the two sides cannot
drift. Change the format only by adding a new version (`nart2:`), never by
editing version 1.

The code is a secret: it holds the engine's key. Never save, publish or log it.

## Format

```
nart1:<payload>
```

- `nart1:` is a fixed, case-sensitive prefix.
- `<payload>` is the **base64url** encoding (RFC 4648 section 5, alphabet
  `A-Z a-z 0-9 - _`) of a UTF-8 JSON object, **without `=` padding**.
  Standard base64 (`+`, `/`) and padded payloads are refused.
- The whole code, after trimming spaces and line breaks around it, is at most
  **2048 bytes**.

The JSON object has exactly two members, both strings:

| Member | Meaning |
| --- | --- |
| `u` | The engine's base address: `https://host[:port]`, an optional trailing `/`, nothing else. |
| `k` | The engine's key (llama-server `--api-key`), sent as `Authorization: Bearer <k>`. |

Any other member, a missing member, a member that is not a string, a repeated
member, or JSON that is not an object makes the code invalid. Member order and
whitespace inside the JSON do not matter.

### The key (`k`)

- 32 to 256 characters.
- Only `A-Z a-z 0-9 - _ . ~` (so it is always a valid header value).
- Python: `secrets.token_urlsafe(32)` gives 43 suitable characters.

### The address (`u`)

- `https://` to any host name or IP address.
- `http://` only to:
  - the private local network: `10.0.0.0/8`, `172.16.0.0/12`,
    `192.168.0.0/16`, `169.254.0.0/16`, or a name ending in `.local`.
    Nart accepts these with a visible warning that anyone on that network
    could read the messages and the key;
  - this computer (`127.0.0.0/8`, `[::1]`, or exactly `localhost`), for an
    SSH tunnel. No warning: the bytes never leave the computer. A name
    ending in `.localhost` is treated as public and refused over `http://`.
- `http://` to anything else is refused, including IPv6 addresses other than
  `[::1]`, IPv4-mapped IPv6, and `100.64.0.0/10`.
- No sign-in part (`user:pw@`), no path other than `/`, no `?query`, no
  `#fragment`. The host may not be `0.0.0.0` or `[::]`.
- IP addresses are judged after parsing (WHATWG rules), so
  `http://0x0a.0.0.1` is `10.0.0.1`; a name such as `10.0.0.1.nip.io` is a
  domain name and so counts as public.

## Examples

The blocks below are machine-read. One example per line; lines starting with
`#` are comments. Fields are separated by ` | `.

**Valid** lines: `code | normalized address | key | warning`, where
`warning` is `yes` for plain http on the local network.

**Invalid** lines: `code | reason`, where `reason` is one of:
`bad-prefix`, `too-long`, `bad-encoding`, `bad-json`, `short-key`, `bad-key`,
`not-web`, `http-public`, `address-extras`, `bad-host`.

Two cases are rules rather than lines, because they cannot be written here:

- `too-long`: any code over 2048 bytes, for example a valid code whose key
  is 2100 characters (the length check comes before every other check).
- Spaces or line breaks around a valid code are ignored.

```nart-valid
nart1:eyJ1IjoiaHR0cHM6Ly9xdWlldC1yaXZlci0xMjM0LnRyeWNsb3VkZmxhcmUuY29tIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | https://quiet-river-1234.trycloudflare.com/ | kq3Zr8VtN0pXw2Lm7HcY5sDf9GbJ1uEaTo4Ri6WxQzA | no
nart1:eyJ1IjoiaHR0cHM6Ly9ncHUuZXhhbXBsZS5uZXQ6ODQ0My8iLCJrIjoiUTh0UWYycFdtOVhyWjR2TDB5TnM2S2RCM2hKYzdHYUUxdVJpVG81V3hfLSJ9 | https://gpu.example.net:8443/ | Q8tQf2pWm9XrZ4vL0yNs6KdB3hJc7GaE1uRiTo5Wx_- | no
nart1:eyJ1IjoiaHR0cDovLzE5Mi4xNjguMS4yMDo4MDgwIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | http://192.168.1.20:8080/ | kq3Zr8VtN0pXw2Lm7HcY5sDf9GbJ1uEaTo4Ri6WxQzA | yes
nart1:eyJ1IjoiaHR0cDovL2dwdS1ib3gubG9jYWw6ODA4MCIsImsiOiIwMTIzNDU2Nzg5YWJjZGVmZ2hpamtsbW5vcHFyc3R1diJ9 | http://gpu-box.local:8080/ | 0123456789abcdefghijklmnopqrstuv | yes
nart1:eyJ1IjoiaHR0cDovLzEyNy4wLjAuMTo4MDgwIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | http://127.0.0.1:8080/ | kq3Zr8VtN0pXw2Lm7HcY5sDf9GbJ1uEaTo4Ri6WxQzA | no
nart1:eyJ1IjoiaHR0cHM6Ly9bMjAwMTpkYjg6OjddOjg0NDMiLCJrIjoia3EzWnI4VnROMHBYdzJMbTdIY1k1c0RmOUdiSjF1RWFUbzRSaTZXeFF6QSJ9 | https://[2001:db8::7]:8443/ | kq3Zr8VtN0pXw2Lm7HcY5sDf9GbJ1uEaTo4Ri6WxQzA | no
nart1:eyAgImsiOiAia3EzWnI4VnROMHBYdzJMbTdIY1k1c0RmOUdiSjF1RWFUbzRSaTZXeFF6QSIsICAidSI6ICJodHRwczovL3N3YXBwZWQuZXhhbXBsZS5vcmciIH0 | https://swapped.example.org/ | kq3Zr8VtN0pXw2Lm7HcY5sDf9GbJ1uEaTo4Ri6WxQzA | no
```
```nart-invalid
nart2:eyJ1IjoiaHR0cHM6Ly9xdWlldC1yaXZlci0xMjM0LnRyeWNsb3VkZmxhcmUuY29tIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | bad-prefix
NART1:eyJ1IjoiaHR0cHM6Ly9xdWlldC1yaXZlci0xMjM0LnRyeWNsb3VkZmxhcmUuY29tIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | bad-prefix
eyJ1IjoiaHR0cHM6Ly9xdWlldC1yaXZlci0xMjM0LnRyeWNsb3VkZmxhcmUuY29tIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | bad-prefix
nart1:%%%not*base64%%% | bad-encoding
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekF4In0= | bad-encoding
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tLz8/Pj4iLCJrIjoia3EzWnI4VnROMHBYdzJMbTdIY1k1c0RmOUdiSjF1RWFUbzRSaTZXeFF6QSJ9 | bad-encoding
nart1: | bad-encoding
nart1:bm90IGpzb24gYXQgYWxs | bad-json
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIn0 | bad-json
nart1:eyJrIjoia3EzWnI4VnROMHBYdzJMbTdIY1k1c0RmOUdiSjF1RWFUbzRSaTZXeFF6QSJ9 | bad-json
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEiLCJ4IjoxfQ | bad-json
nart1:eyJ1Ijo0MiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | bad-json
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIiwiayI6MTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDV9 | bad-json
nart1:WyJodHRwczovL2EuZXhhbXBsZS5jb20iLCJrcTNacjhWdE4wcFh3MkxtN0hjWTVzRGY5R2JKMXVFYVRvNFJpNld4UXpBIl0 | bad-json
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIiwidSI6Imh0dHBzOi8vYi5leGFtcGxlLmNvbSIsImsiOiJrcTNacjhWdE4wcFh3MkxtN0hjWTVzRGY5R2JKMXVFYVRvNFJpNld4UXpBIn0 | bad-json
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIiwiayI6IjAxMjM0NTY3ODlhYmNkZWZnaGlqa2xtbm9wcXJzdHUifQ | short-key
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIiwiayI6IiJ9 | short-key
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIiwiayI6IjAxMjM0NTY3ODlhYmNkZWZnaGlqa2xtbm9wcXJzdHV2IHNwYWNlcyBpbnNpZGUifQ | bad-key
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIiwiayI6IjAxMjM0NTY3ODlhYmNkZWZnaGlqa2xtbm9wcXJzdHV2XHUwMGU5XHUwMGU5In0 | bad-key
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tIiwiayI6ImFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhIn0 | bad-key
nart1:eyJ1IjoiaHR0cDovL3F1aWV0LXJpdmVyLTEyMzQudHJ5Y2xvdWRmbGFyZS5jb20iLCJrIjoia3EzWnI4VnROMHBYdzJMbTdIY1k1c0RmOUdiSjF1RWFUbzRSaTZXeFF6QSJ9 | http-public
nart1:eyJ1IjoiaHR0cDovLzguOC44Ljg6ODA4MCIsImsiOiJrcTNacjhWdE4wcFh3MkxtN0hjWTVzRGY5R2JKMXVFYVRvNFJpNld4UXpBIn0 | http-public
nart1:eyJ1IjoiaHR0cDovL1tmZDAwOjoxXTo4MDgwIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | http-public
nart1:eyJ1IjoiZnRwOi8vMTkyLjE2OC4xLjIwIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | not-web
nart1:eyJ1Ijoibm90IGEgdXJsIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | not-web
nart1:eyJ1IjoiamF2YXNjcmlwdDphbGVydCgxKSIsImsiOiJrcTNacjhWdE4wcFh3MkxtN0hjWTVzRGY5R2JKMXVFYVRvNFJpNld4UXpBIn0 | not-web
nart1:eyJ1IjoiaHR0cHM6Ly91c2VyOnB3QGEuZXhhbXBsZS5jb20iLCJrIjoia3EzWnI4VnROMHBYdzJMbTdIY1k1c0RmOUdiSjF1RWFUbzRSaTZXeFF6QSJ9 | address-extras
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tLyN4IiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | address-extras
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tLz9rPTEiLCJrIjoia3EzWnI4VnROMHBYdzJMbTdIY1k1c0RmOUdiSjF1RWFUbzRSaTZXeFF6QSJ9 | address-extras
nart1:eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUuY29tL3YxIiwiayI6ImtxM1pyOFZ0TjBwWHcyTG03SGNZNXNEZjlHYkoxdUVhVG80Umk2V3hRekEifQ | address-extras
nart1:eyJ1IjoiaHR0cHM6Ly8wLjAuMC4wOjgwODAiLCJrIjoia3EzWnI4VnROMHBYdzJMbTdIY1k1c0RmOUdiSjF1RWFUbzRSaTZXeFF6QSJ9 | bad-host
nart1:eyJ1IjoiaHR0cHM6Ly8iLCJrIjoia3EzWnI4VnROMHBYdzJMbTdIY1k1c0RmOUdiSjF1RWFUbzRSaTZXeFF6QSJ9 | bad-host
```
