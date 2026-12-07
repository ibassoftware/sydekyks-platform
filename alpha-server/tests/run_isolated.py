"""Run the API suite against a fresh local database with generated test credentials."""
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import tempfile
import time
import urllib.request
from uuid import uuid4
from recovery import rehearsal

SERVER = Path(__file__).resolve().parents[1]
PRIVATE = SERVER.parents[2] / "output/private/platform-alpha"


def docker(*args):
    return subprocess.check_output(["docker", *args], text=True, timeout=30).strip()


def reconcile_fixture(directory, env, container):
    # The synthetic Kestrel receipt in the seed confirms a ten-subunit tool charge.
    request = {"workspace":"northstar", "run_id":"north-run-5", "outcome":"charged",
               "llm_units":0, "tool_units":10, "evidence":"Seeded capture receipt CAPTURE-SEED-KESTREL01"}
    path = directory / "receipt.json"
    for delta, success in [(11, False), (10, True), (10, True), (9, False)]:
        path.write_text(json.dumps({**request, "tool_units":delta}))
        result = subprocess.run([SERVER / "target/debug/sydekyks-alpha", "reconcile", path], env=env,
                                capture_output=True, timeout=10)
        if (result.returncode == 0) != success:
            raise AssertionError("Unexpected reconciliation result")
    result = docker("exec",container,"psql","-U","alpha_qa","-d","alpha_qa","-At","-c",
                    "SELECT count(*) FROM operator_reconciliation WHERE workspace='northstar' AND run_id='north-run-5'",
                    "-c","SELECT llm,tools,held FROM credit_journal WHERE workspace='northstar' AND run_id='north-run-5' ORDER BY id DESC LIMIT 1")
    assert result.splitlines() == ["1", "20|16|0"]
    print("PASS operator reconciliation, hold release, duplicate receipt and conflicting evidence")


def check(directory):
    seed = json.loads((SERVER / "seed.json").read_text())
    people = {p["email"]: p["id"] for ws in seed for p in ws["people"]}
    accounts = [{"person": person, "email": email, "password": secrets.token_urlsafe(24)}
                for email, person in people.items()]
    password = secrets.token_hex(24)
    (directory / "accounts.json").write_text(json.dumps({"accounts": accounts}))
    (directory / "local.json").write_text(json.dumps({
        "encryption_key": secrets.token_hex(32), "event_key": secrets.token_hex(32)
    }))
    (directory / "providers.json").write_text(json.dumps({
        "managed_mode":"test", "allow_test_byok": True, "deepseek_key":"", "deepseek_model":"test",
        "openai_model":"test", "composio_key":"", "composio_gmail_auth_config":""
    }))
    db_env = directory / "postgres.env"
    db_env.write_text(f"POSTGRES_USER=alpha_qa\nPOSTGRES_DB=alpha_qa\nPOSTGRES_PASSWORD={password}\n")
    name = "sydekyks-alpha-test-" + uuid4().hex[:12]
    label = "com.sydekyks.purpose=isolated-acceptance"
    container = docker("run","--rm","--detach","--pull=never","--label",label,"--name",name,
                       "--publish","127.0.0.1::5432","--tmpfs","/var/lib/postgresql/data",
                       "--env-file",str(db_env),"postgres:16-alpine")
    service = None
    try:
        db_port = docker("port",container,"5432/tcp").removeprefix("127.0.0.1:")
        assert db_port.isdigit()
        for _ in range(60):
            if subprocess.run(["docker","exec",container,"pg_isready","-h","127.0.0.1","-U","alpha_qa"],
                              stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode == 0:
                break
            time.sleep(.25)
        else:
            raise RuntimeError("Test PostgreSQL did not become ready")
        with socket.socket() as bound:
            bound.bind(("127.0.0.1",0))
            port = bound.getsockname()[1]
        origin = f"http://127.0.0.1:{port}"
        env = dict(os.environ, ALPHA_PORT=str(port), ALPHA_FRONTEND=str(SERVER.parent / "frontend-preview/dist"),
                   ALPHA_CONFIG_FILE=str(directory / "providers.json"), ALPHA_LOCAL_FILE=str(directory / "local.json"),
                   ALPHA_ACCOUNTS_FILE=str(directory / "accounts.json"),
                   ALPHA_DATABASE_URL=f"postgresql://alpha_qa:{password}@127.0.0.1:{db_port}/alpha_qa")
        service = subprocess.Popen([SERVER / "target/debug/sydekyks-alpha"],env=env,stdout=subprocess.DEVNULL)
        for _ in range(60):
            if service.poll() is not None:
                raise RuntimeError("Isolated alpha exited")
            try:
                with urllib.request.urlopen(origin + "/api/ready",timeout=1) as res:
                    if json.load(res).get("managedMode") == "test":
                        break
            except OSError:
                pass
            time.sleep(.25)
        else:
            raise RuntimeError("Isolated alpha did not become ready")
        subprocess.run(["node","--test",str(SERVER / "tests/acceptance.mjs")],check=True,timeout=120,
                       env=dict(os.environ, SYDEKYKS_ALPHA_URL=origin, SYDEKYKS_QA_PRIVATE_DIR=str(directory), SYDEKYKS_ISOLATED_ACCEPTANCE="1"))
        reconcile_fixture(directory, env, container)
        rehearsal(directory, env, container)
    finally:
        try:
            if service is not None and service.poll() is None:
                service.send_signal(signal.SIGINT)
                service.wait(timeout=50)
        finally:
            owner = docker("inspect","--format",'{{index .Config.Labels "com.sydekyks.purpose"}}',container)
            if owner == "isolated-acceptance":
                docker("stop",container)


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir=PRIVATE, prefix="disposable-qa-") as temp:
        check(Path(temp))
