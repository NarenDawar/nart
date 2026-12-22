# Connections

Connections let the model use other programs on your PC through MCP, the same kind of servers that Claude Desktop and Cursor use: files, git, a notes app, a database.

**A connection is a separate program.** It runs with your permissions and can use the internet on its own. Nart cannot see or log what it sends. Only add programs you trust.

## Adding one

1. Open **Settings, Connections**.
2. Paste a Claude Desktop config, or fill in the name, command and arguments.
3. Nart shows the exact command it will run. Nothing starts until you agree.

Many servers need Node.js or Python, which Nart does not install for you.

## When the model wants to use one

Nart stops and shows what the model wants to run. Choose **Allow once**, **Always allow** or **Don't allow**. Always allow is remembered for that tool only.

## Good to know

- Each connection's tools take up part of the model's memory on every message. If they are too big, Nart leaves them out and says so. Turn off the ones you do not need in Settings.
- Only programs on this PC work. Servers with a web address are not supported.
- Connections stop when Nart closes.
