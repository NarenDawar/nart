"""Checks that the notebook parses and holds what the plan requires.

The notebook runs only on Kaggle (two T4s, internet), so these tests read it
instead of running it: valid notebook JSON, every code cell is valid Python,
the pinned values have the right shape, and the required flags are present.
"""

import ast
import re
from pathlib import Path

import nbformat
import pytest
from IPython.core.inputtransformer2 import TransformerManager

HERE = Path(__file__).parent
NOTEBOOK = HERE / "nart-remote-engine.ipynb"
README = HERE / "README.md"
HELPER = HERE / "print_code.py"

nb = nbformat.read(NOTEBOOK, as_version=4)
CODE = [c for c in nb.cells if c.cell_type == "code"]
MARKDOWN = [c for c in nb.cells if c.cell_type == "markdown"]
ALL_TEXT = "\n".join(c.source for c in nb.cells)


def step_cells() -> dict[int, str]:
    out = {}
    for c in CODE:
        m = re.match(r"# Step (\d)\b", c.source)
        if m:
            out[int(m.group(1))] = c.source
    return out


def literal(name: str):
    """The value of a top-level `name = <literal>` in a code cell."""
    for c in CODE:
        for node in ast.parse(TransformerManager().transform_cell(c.source)).body:
            if (
                isinstance(node, ast.Assign)
                and len(node.targets) == 1
                and isinstance(node.targets[0], ast.Name)
                and node.targets[0].id == name
            ):
                return ast.literal_eval(node.value)
    raise AssertionError(f"no top-level {name} = <literal> in the notebook")


def test_notebook_is_valid_and_has_no_saved_output():
    nbformat.validate(nb)
    for c in CODE:
        assert c.outputs == []
        assert c.execution_count is None


def test_every_code_cell_is_valid_python():
    for i, c in enumerate(CODE):
        python = TransformerManager().transform_cell(c.source)
        ast.parse(python, filename=f"code cell {i}")


def test_nbconvert_script_parses():
    from nbconvert import PythonExporter

    script, _ = PythonExporter().from_notebook_node(nb)
    ast.parse(script)


def test_has_the_seven_steps_in_order():
    steps = step_cells()
    assert sorted(steps) == [1, 2, 3, 4, 5, 6, 7]
    positions = [ALL_TEXT.index(steps[n]) for n in range(1, 8)]
    assert positions == sorted(positions)


def test_first_cell_is_plain_and_marks_everything_unverified():
    first = nb.cells[0]
    assert first.cell_type == "markdown"
    text = first.source
    assert "unverified" in text.lower()
    assert "owner" in text.lower()
    assert "GPU T4 x2" in text
    assert "Internet" in text
    assert "Run all" in text


def test_step_1_says_plainly_how_to_fix_gpus_and_internet():
    s = step_cells()[1]
    assert "GPU T4 x2" in s
    assert "Internet" in s
    assert "nvidia-smi" in s


def test_helper_cell_is_the_real_helper_file():
    cells = [c for c in CODE if c.source.startswith("%%writefile print_code.py\n")]
    assert len(cells) == 1
    body = cells[0].source.split("\n", 1)[1]
    assert body.rstrip("\n") == HELPER.read_text(encoding="utf-8").rstrip("\n")
    # It sits before the first cell that imports it (the tunnel check in step 6).
    assert nb.cells.index(cells[0]) < nb.cells.index(
        next(c for c in CODE if c.source.startswith("# Step 6"))
    )


def test_no_em_dashes_anywhere():
    for path in (NOTEBOOK, README, HELPER, HERE / "connection-code.md"):
        assert "—" not in path.read_text(encoding="utf-8"), path.name


def test_nothing_floats_on_latest_or_main():
    assert "releases/latest" not in ALL_TEXT
    assert "/resolve/main" not in ALL_TEXT
    assert "--depth 1 --branch main" not in ALL_TEXT


def test_llama_pin():
    llama = literal("LLAMA")
    assert re.fullmatch(r"b\d+", llama["tag"])
    assert re.fullmatch(r"[0-9a-f]{40}", llama["commit"])
    for part in ("binary", "cudart"):
        assert re.fullmatch(r"[0-9a-f]{64}", llama[part]["sha256"])
        assert llama["tag"] in llama[part]["name"]
        assert "cuda-12" in llama[part]["name"] and llama[part]["name"].endswith("x64.tar.gz")
        assert llama[part]["size_bytes"] > 0
    assert llama["repo"] == "https://github.com/ggml-org/llama.cpp"
    assert llama["min_glibc"] == (2, 38)  # what the pinned binary was built against
    assert llama["min_driver"] >= 570  # CUDA 12.8 PTX for the T4


def test_cloudflared_pin():
    cf = literal("CLOUDFLARED")
    assert re.fullmatch(r"[0-9a-f]{64}", cf["sha256"])
    assert cf["name"] == "cloudflared-linux-amd64"
    assert cf["tag"] in cf["url"] and cf["url"].endswith("/" + cf["name"])
    assert cf["url"].startswith("https://github.com/cloudflare/cloudflared/releases/download/")


def test_models_are_curated_pinned_and_permissive():
    models = literal("MODELS")
    default = literal("DEFAULT_MODEL")
    assert 2 <= len(models) <= 5
    assert default in models
    aliases = set()
    for model_id, m in models.items():
        assert re.fullmatch(r"[a-z0-9][a-z0-9.\-]*", model_id)
        assert m["license"] in ("apache-2.0", "mit")
        assert re.fullmatch(r"[0-9a-f]{40}", m["revision"])
        assert re.fullmatch(r"[0-9a-f]{64}", m["sha256"])
        assert m["file"].endswith(".gguf") and "/" not in m["file"]
        assert m["size_bytes"] > 1_000_000_000
        # Two T4s hold 32 GB in all; leave room for the context and buffers.
        assert m["size_bytes"] < 24 * 1024**3
        assert 8192 <= m["ctx"] <= 262144
        assert m["repo"].count("/") == 1
        aliases.add(model_id)
    assert len(aliases) == len(models)


def test_default_model_is_explained_in_a_markdown_cell():
    default = literal("DEFAULT_MODEL")
    explained = [c for c in MARKDOWN if default in c.source and "why" in c.source.lower()]
    assert explained, "a markdown cell must say why the default was chosen"


def test_key_comes_from_secrets_token_urlsafe_32():
    s = step_cells()[4]
    assert "secrets.token_urlsafe(32)" in s


def test_the_key_is_never_printed_outside_the_code_box():
    for n, src in step_cells().items():
        if n == 7:
            continue  # step 7 only hands the key to print_code.format_code
        for call in re.findall(r"print\(.*\)", src):
            assert "KEY" not in call, call
            assert "command" not in call, call  # the server command holds the key


def test_server_flags_are_all_there():
    s = step_cells()[5]
    for flag in (
        '"--host", "127.0.0.1"',
        '"--api-key", KEY',
        '"--alias", MODEL_ID',
        '"-ngl", "99"',
        '"-np", "1"',
        '"--jinja"',
        '"--no-webui"',
        '"--split-mode", "layer"',
        '"--tensor-split", "1,1"',
    ):
        assert flag in s, flag
    # The endpoints the app needs, checked before any code is printed.
    for endpoint in ("/v1/models", "/props", "/tokenize", "/apply-template"):
        assert endpoint in s, endpoint


def test_tunnel_is_a_no_account_quick_tunnel():
    s = step_cells()[6]
    assert '"tunnel"' in s and '"--url"' in s
    assert "127.0.0.1" in s
    assert "trycloudflare.com" in s


def test_step_6_probes_streaming_through_the_tunnel():
    s = step_cells()[6]
    assert "import print_code" in s
    assert '"stream": True' in s
    assert "/v1/chat/completions" in s
    assert "collect_arrivals" in s and "judge_streaming" in s
    assert "ProxyHandler({})" in s  # no proxy sees the key header
    # The clock starts before the request goes out, not when the headers arrive.
    assert s.index("time.monotonic()") < s.index("OPENER.open(request, timeout=120)")
    assert "start=started" in s
    assert "print(verdict.message)" in s
    # A buffered tunnel only warns; it must not stop the notebook.
    assert "stop_here(verdict" not in s


def test_step_7_prints_through_the_helper_and_warns():
    s = step_cells()[7]
    assert "import print_code" in s or "from print_code import" in s
    assert "format_code" in s
    assert "CodeDisplay" in s
    assert "seconds_left" in s
    assert "is_saved_run" in s
    assert "Do not save" in s or "do not save" in s.lower()


def test_readme_covers_the_required_points():
    text = README.read_text(encoding="utf-8")
    low = text.lower()
    assert "unverified" in low
    for needle in (
        "GPU T4 x2",
        "12 hours",
        "30 GPU hours",
        "terms",
        "close",
        "Google",
        "Cloudflare",
        "connection code",
    ):
        assert needle in text or needle.lower() in low, needle
    # Three short steps, matching the in-app text.
    assert len(re.findall(r"(?m)^[123]\. ", text)) >= 3
    assert "saved" in low and "cannot" in low or "can't" in low
