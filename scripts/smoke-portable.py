#!/usr/bin/env python3
"""Disposable POSIX upgrade with a loopback HTTPS gateway and no user profiles."""

import argparse
import http.server
import json
import os
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import venv
from contextlib import contextmanager
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
MODEL = "saved-fixture"
REQUESTS = []


class Gateway(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send(self, value, mime="application/json"):
        body = (value if isinstance(value, str) else json.dumps(value)).encode()
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        REQUESTS.append(self.path)
        if self.path == "/v1/models":
            self.send({"data": [{"id": "another-model"}, {"id": MODEL}]})
        else:
            self.send({})

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        REQUESTS.append(self.path.split("?")[0])
        if self.path.startswith("/v1/responses"):
            msg = {
                "type": "message",
                "id": "msg_fixture",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": "OK", "annotations": []}],
            }
            result = {
                "id": "resp_fixture",
                "object": "response",
                "model": MODEL,
                "status": "completed",
                "output": [msg],
                "created_at": int(time.time()),
                "usage": {"input_tokens": 10, "output_tokens": 1, "total_tokens": 11},
            }
            events = [
                {
                    "type": "response.created",
                    "response": dict(result, output=[], status="in_progress"),
                },
                {
                    "type": "response.output_item.added",
                    "output_index": 0,
                    "item": dict(msg, content=[]),
                },
                {
                    "type": "response.output_text.delta",
                    "output_index": 0,
                    "content_index": 0,
                    "item_id": msg["id"],
                    "delta": "OK",
                },
                {"type": "response.output_item.done", "output_index": 0, "item": msg},
                {"type": "response.completed", "response": result},
            ]
            self.send(
                "".join(
                    f"event: {event['type']}\ndata: {json.dumps(event)}\n\n"
                    for event in events
                ),
                "text/event-stream",
            )
        elif self.path.startswith("/v1/chat/completions"):
            usage = {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11}

            def chunk(delta, finish=None):
                return {
                    "id": "chatcmpl-fixture",
                    "object": "chat.completion.chunk",
                    "model": MODEL,
                    "created": int(time.time()),
                    "usage": usage,
                    "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
                }

            rows = [chunk({"role": "assistant", "content": "OK"}), chunk({}, "stop")]
            self.send(
                "".join(f"data: {json.dumps(row)}\n\n" for row in rows)
                + "data: [DONE]\n\n",
                "text/event-stream",
            )
        else:
            self.send({"answer": "OK"})


@contextmanager
def gateway(root):
    # Only public certificates leave the private temporary credentials directory.
    secrets = REPO / ".runtime/credentials"
    secrets.mkdir(mode=0o700, parents=True, exist_ok=True)
    assert secrets.stat().st_mode & 0o077 == 0
    with tempfile.TemporaryDirectory(dir=secrets) as tls:

        def openssl(*args):
            subprocess.run(
                ["openssl", *args], cwd=tls, check=True, stderr=subprocess.PIPE
            )

        openssl(
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=Disposable test CA",
            "-keyout",
            "ca.key",
            "-out",
            "ca.pem",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
        )
        openssl(
            "req",
            "-new",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-subj",
            "/CN=localhost",
            "-keyout",
            "server.key",
            "-out",
            "server.csr",
        )
        (Path(tls) / "ext").write_text(
            "subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n"
        )
        openssl(
            "x509",
            "-req",
            "-in",
            "server.csr",
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-days",
            "1",
            "-extfile",
            "ext",
            "-out",
            "server.pem",
        )
        for key in Path(tls).glob("*.key"):
            assert key.stat().st_mode & 0o077 == 0
        ca = (Path(tls) / "ca.pem").read_bytes()
        public = ssl.create_default_context().get_ca_certs(binary_form=True)
        assert public, "Python needs a public CA store"
        (root / "public.pem").write_text("".join(map(ssl.DER_cert_to_PEM_cert, public)))
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(Path(tls) / "server.pem", Path(tls) / "server.key")
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Gateway) as server:
            server.socket = context.wrap_socket(server.socket, server_side=True)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                yield f"https://127.0.0.1:{server.server_port}", ca
            finally:
                server.shutdown()


def install(home, name, binary):
    root = home / "data/installations" / name
    (root / "current").mkdir(parents=True, exist_ok=True)
    (root / "state.json").write_text(json.dumps({"current": "current"}))
    (root / "current/receipt.json").write_text(
        json.dumps({"version": "fixture", "binary": binary})
    )
    return root / "current"


def python_agent(home):
    dest = install(home, "vibe", "venv/bin/vibe") / "venv"
    venv.create(dest, with_pip=False)
    entry = dest / "bin/vibe"
    # Shell trampoline also handles the space in Application Support.
    entry.write_text(f'''#!/bin/sh
exec "{dest}/bin/python" -c 'import os, urllib.request
assert os.environ["REQUESTS_CA_BUNDLE"] == os.environ["SSL_CERT_FILE"]
print(urllib.request.urlopen(os.environ["FIXTURE_URL"]+"/python", timeout=5).status)'
''')
    entry.chmod(0o700)


def qwen_fixture(home):
    dest = install(home, "qwencode", "node_modules/.bin/qwen") / "node_modules"
    package = dest / "@qwen-code/qwen-code"
    package.mkdir(parents=True)
    (package / "package.json").write_text('{"engines":{"node":">=22"}}')
    (dest / ".bin").mkdir()
    (dest / ".bin/qwen").symlink_to("../@qwen-code/qwen-code/cli.js")
    entry = package / "cli.js"
    entry.write_text("""#!/usr/bin/env node
const fs = require('node:fs')
const state = process.env.QWEN_HOME + '/session.json'
const send = obj => console.log(JSON.stringify({jsonrpc:'2.0', ...obj}))
require('node:readline').createInterface({input:process.stdin}).on('line', async line => {
  const {id,method,params} = JSON.parse(line)
  let result = {}
  if (method === 'initialize') result = {protocolVersion:1}
  if (method === 'session/new') {
    fs.writeFileSync(state, JSON.stringify({sessionId:'saved'}), {mode:0o600})
    result = {sessionId:'saved'}
  }
  if (method === 'session/load' && JSON.parse(fs.readFileSync(state)).sessionId !== params.sessionId) process.exit(2)
  if (method === 'session/prompt') {
    const response = await fetch(process.env.FIXTURE_URL+'/node',{method:'POST', body:'{}'})
    const {answer} = await response.json()
    send({method:'session/update',params:{sessionId:params.sessionId,update:{sessionUpdate:'agent_message_chunk',content:{type:'text',text:answer}}}})
    result = {stopReason:'end_turn'}
  }
  send({id,result})
})
""")
    entry.chmod(0o700)


def acp(cmd, env, cwd, *, session=None, prompt=False, initialize_only=False):
    with subprocess.Popen(
        cmd,
        cwd=cwd,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
        text=True,
    ) as proc:

        def stop():
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)

        timer = threading.Timer(50, stop)
        timer.start()
        chunks = []

        def rpc(i, method, params):
            print(
                json.dumps(
                    {"jsonrpc": "2.0", "id": i, "method": method, "params": params}
                ),
                file=proc.stdin,
                flush=True,
            )
            for line in proc.stdout:
                reply = json.loads(line)
                if reply.get("method") == "session/update":
                    update = reply["params"]["update"]
                    if update["sessionUpdate"] == "agent_message_chunk":
                        chunks.append(update["content"].get("text", ""))
                if reply.get("id") == i and "method" not in reply:
                    assert "result" in reply, (
                        method,
                        reply.get("error", {}).get("message"),
                    )
                    return reply["result"]
            raise RuntimeError(f"{cmd[0].name} exited during {method}")

        try:
            assert (
                rpc(1, "initialize", {"protocolVersion": 1, "clientCapabilities": {}})[
                    "protocolVersion"
                ]
                == 1
            )
            if initialize_only:
                return
            args = {"cwd": str(cwd), "mcpServers": []}
            if session:
                rpc(2, "session/load", dict(args, sessionId=session))
            else:
                session = rpc(2, "session/new", args)["sessionId"]
            if prompt:
                result = rpc(
                    3,
                    "session/prompt",
                    {
                        "sessionId": session,
                        "prompt": [{"type": "text", "text": "Reply OK."}],
                    },
                )
                assert result["stopReason"] == "end_turn" and "OK" in "".join(chunks)
            return session
        finally:
            timer.cancel()
            stop()


def run(args, root, url, ca):
    old = root / "release-previous/portable"
    home = root / "Application Support/llm-harnesses/isolated"
    cwd = root / "workspace"
    cwd.mkdir()
    conf = old / "config"
    conf.mkdir(parents=True)
    (conf / "local-ca.pem").write_bytes(ca)
    (conf / "ca-bundle.pem").write_bytes((root / "public.pem").read_bytes() + ca)
    (conf / "config.toml").write_text(
        f'default_endpoint="local"\n[endpoints.local]\nbase_url="{url}/v1"\nauth={{mode="none"}}\n'
    )
    nvm = root / "nvm"
    old_bin = nvm / "versions/node/v22.0.0/bin"
    old_bin.mkdir(parents=True)
    (old_bin / "node").symlink_to(args.node)
    env = {
        "HOME": str(root),
        "PATH": "/usr/bin:/bin",
        "NVM_DIR": str(nvm),
        "LLM_HARNESS_HOME": str(old),
        "FIXTURE_URL": url,
        "PYTHONDONTWRITEBYTECODE": "1",
    }

    def cli(*argv, overrides=None, success=True):
        result = subprocess.run(
            [args.bin / argv[0], *argv[1:]],
            check=False,
            cwd=cwd,
            env={**env, **(overrides or {})},
            capture_output=True,
            text=True,
            timeout=60,
        )
        assert (result.returncode == 0) == success, (argv, result.stderr[-600:])
        return result.stdout

    def refresh():
        before = REQUESTS.count("/v1/models")
        assert MODEL in cli("llm-harnesses", "catalog", "--refresh")
        assert REQUESTS.count("/v1/models") > before

    if args.public:
        public_url = "https://registry.npmjs.org/npm/latest"
        subprocess.run(
            [
                args.node,
                "-e",
                "fetch(process.argv[1]).then(r=>{if(!r.ok)process.exit(1)})",
                public_url,
            ],
            env={**env, "NODE_EXTRA_CA_CERTS": str(conf / "local-ca.pem")},
            check=True,
            timeout=20,
        )
        subprocess.run(
            [
                sys.executable,
                "-c",
                "import urllib.request,sys; assert urllib.request.urlopen(sys.argv[1],timeout=15).status==200",
                public_url,
            ],
            env={**env, "SSL_CERT_FILE": str(conf / "ca-bundle.pem")},
            check=True,
        )
        cargo_env = {
            k: v
            for k, v in os.environ.items()
            if k not in ("SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS", "REQUESTS_CA_BUNDLE")
        }
        subprocess.run(
            [
                "cargo",
                "test",
                "-p",
                "harness-core",
                "--test",
                "https",
                "public_roots",
                "--",
                "--ignored",
            ],
            cwd=REPO,
            env={**cargo_env, "LLM_HARNESS_HOME": str(old)},
            check=True,
        )
        print(
            "PASS: public roots with the combined bundle (Rust discovery/download, Python, Node)"
        )
    python_agent(old)
    qwen_fixture(old)
    refresh()
    agent = [args.bin / "qwen", "--acp", "--model", MODEL]
    session = acp(agent, env, cwd)
    original = old / "data/homes/qwencode/session.json"
    saved = original.read_bytes()
    shutil.copytree(old, home, symlinks=True, ignore=shutil.ignore_patterns("locks"))
    shutil.rmtree(home / "data/installations/vibe")
    python_agent(home)
    old.parent.rename(root / "release-aside")
    env["LLM_HARNESS_HOME"] = str(home)
    rows = json.loads(cli("llm-harnesses", "list"))
    assert all(r["home"].startswith(str(home)) for r in rows)
    assert sum(r["installed"] and bool(r["binary"]) for r in rows) == 2
    assert list((home / "cache/catalogs").glob("*.json"))
    refresh()
    assert MODEL in json.loads(cli("qwen", "--orca-models-json"))["selected"]
    acp(agent[:2], env, cwd, session=session, prompt=True)
    assert "/node" in REQUESTS and "200" in cli("vibe", "--version")
    before = REQUESTS.count("/node")
    try:
        acp(
            agent[:2],
            {**env, "NODE_EXTRA_CA_CERTS": str(root / "public.pem")},
            cwd,
            session=session,
            prompt=True,
        )
    except RuntimeError as failure:
        assert "session/prompt" in str(failure)
    else:
        raise AssertionError("Node trusted a private server without its CA")
    assert REQUESTS.count("/node") == before
    assert "/python" in REQUESTS
    assert (home / "data/homes/qwencode/session.json").stat().st_mode & 0o777 == 0o600
    cli(
        "vibe",
        "--version",
        overrides={
            "SSL_CERT_FILE": str(root / "public.pem"),
            "REQUESTS_CA_BUNDLE": str(root / "public.pem"),
        },
        success=False,
    )
    (root / "release-aside").rename(old.parent)
    assert original.read_bytes() == saved
    acp(agent[:2], {**env, "LLM_HARNESS_HOME": str(old)}, cwd, session=session)
    print(
        "PASS: disposable migration, fresh HTTPS catalog, saved model/session, Node ACP turn, rebuilt Python venv, rollback"
    )
    if args.installations:
        installed_agents(args, root, env, cwd, cli, old_bin)


def installed_agents(args, root, env, cwd, cli, old_bin):
    """Use only installation artifacts. Keep profiles, state, jobs and sessions disposable."""
    home = Path(env["LLM_HARNESS_HOME"])
    target = home / "data/installations"
    for name in ("qwencode", "vibe"):
        shutil.rmtree(target / name)
    for name in ("openclaude", "opencodex", "dsh", "qwencode", "vibe", "hermes"):
        src = args.installations / name
        current = json.loads((src / "state.json").read_text())["current"]
        receipt = json.loads((src / current / "receipt.json").read_text())
        stage = install(home, name, receipt["binary"])
        (stage / "receipt.json").write_text(json.dumps(receipt))
        if name in ("dsh", "qwencode"):
            (stage / "node_modules").symlink_to(src / current / "node_modules")
        else:
            entry = stage / receipt["binary"]
            entry.parent.mkdir(exist_ok=True, parents=True)
            entry.symlink_to(src / current / receipt["binary"])
    for name in ("acp-openclaude", "acp-opencodex"):
        (target / name).mkdir()
        for folder in (args.installations / name).iterdir():
            if folder.is_dir():
                (target / name / folder.name).symlink_to(folder)
    env.update(NO_COLOR="1", npm_config_offline="true", NO_PROXY="127.0.0.1")
    for turn in range(2):
        if turn:
            new_bin = Path(env["NVM_DIR"]) / "versions/node/v24.0.0/bin"
            new_bin.mkdir(parents=True)
            (new_bin / "node").symlink_to(args.next_node)
            shutil.rmtree(old_bin.parent)
        for name in ("openclaude", "opencodex", "qwen"):
            acp([args.bin / name, "--acp"], env, cwd, initialize_only=True)
            print(
                f"PASS: {name} ACP initialized with NVM layout {turn + 1}", flush=True
            )
    patch = root / "empty.patch.json"
    patch.write_text("[]")
    acp(
        [args.bin / "dsh", "acp", "--patch", str(patch)], env, cwd, initialize_only=True
    )
    print("PASS: DeepSeek acp --patch", flush=True)
    for name in ("hermes", "vibe"):
        cli(name, "--version")
        print(f"PASS: {name} Python entry point", flush=True)
    acp([args.bin / "opencodex", "--acp", "--model", MODEL], env, cwd, prompt=True)
    assert "/v1/responses" in REQUESTS
    print("PASS: OpenCodex ACP HTTPS Responses turn", flush=True)
    cli("vibe", "--trust", "--model", MODEL, "--prompt", "Reply OK.")
    assert "/v1/chat/completions" in REQUESTS
    print("PASS: Vibe HTTPS Chat Completions turn", flush=True)
    before = REQUESTS.count("/v1/chat/completions")
    cli("hermes", "chat", "-q", "Reply OK.", "--ignore-rules")
    assert REQUESTS.count("/v1/chat/completions") > before
    print("PASS: Hermes HTTPS Chat Completions turn", flush=True)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=REPO / "target/debug")
    parser.add_argument("--node", type=Path, default=shutil.which("node"))
    parser.add_argument("--public", action="store_true")
    parser.add_argument("--installations", type=Path)
    parser.add_argument("--next-node", type=Path, default=shutil.which("node"))
    options = parser.parse_args()
    if not __debug__:
        raise SystemExit("Run without Python optimization so assertions are checked")
    if not options.node or not options.next_node:
        parser.error("Install Node or specify both --node and --next-node")
    options.bin = options.bin.absolute()
    options.node = options.node.absolute()
    options.next_node = options.next_node.absolute()
    if options.installations:
        options.installations = options.installations.resolve()
    with tempfile.TemporaryDirectory() as tmp, gateway(Path(tmp)) as (url, ca):
        run(options, Path(tmp), url, ca)
