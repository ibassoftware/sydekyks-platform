"""Restore disposable acceptance data and interrupt a real run during settlement."""
import json
from concurrent.futures import ThreadPoolExecutor
from http.cookiejar import CookieJar
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import time
from urllib.request import build_opener, HTTPCookieProcessor, Request
from urllib.error import HTTPError
from uuid import uuid4

BINARY = Path(__file__).resolve().parents[1] / "target/debug/sydekyks-alpha"
RESTORED = "rehearsal_restore"


def psql(container, database, sql):
    return subprocess.check_output(
        ["docker", "exec", container, "psql", "-XAt", "-v", "ON_ERROR_STOP=1", "-U", "alpha_qa", "-d", database, "-c", sql],
        text=True, timeout=30,
    ).strip()


def restore(directory, container):
    dump = directory / "acceptance.dump"
    with dump.open("wb") as stream:
        subprocess.run(["docker", "exec", container, "pg_dump", "-Fc", "-U", "alpha_qa", "alpha_qa"],
                       stdout=stream, check=True, timeout=30)
    psql(container, "alpha_qa", "CREATE DATABASE rehearsal_restore")
    with dump.open("rb") as stream:
        subprocess.run(["docker", "exec", "-i", container, "pg_restore", "-e", "-U", "alpha_qa", "-d", RESTORED],
                       stdin=stream, check=True, timeout=30)
    tables = psql(container, "alpha_qa", "SELECT tablename FROM pg_tables WHERE schemaname='public' ORDER BY tablename")
    for table in tables.splitlines():
        assert table.replace("_", "").isalnum()
        checksum = f"SELECT count(*),md5(COALESCE(string_agg(to_jsonb(t)::text, chr(10) ORDER BY to_jsonb(t)::text),'')) FROM {table} t"
        assert psql(container, "alpha_qa", checksum) == psql(container, RESTORED, checksum), table
    print("PASS fresh logical restore with matching row counts and content for", len(tables.splitlines()), "tables")


def chat_attachments(api, sql):
    # Synthetic metadata in the isolated database. No supplier upload is dispatched.
    file_id = str(uuid4())
    other_id = str(uuid4())
    sql("""INSERT INTO analysis_sessions(workspace,person,agent,subject)
           VALUES ('harbor','jules','harbor-moxie',gen_random_uuid()),
                  ('harbor','ari','harbor-moxie',gen_random_uuid())""")
    sql(f"""INSERT INTO analysis_files(id,workspace,person,agent,name,path,size,kind,sha256,ready)
            VALUES ('{file_id}','harbor','jules','harbor-moxie','notes.txt','a.txt',7,'input',repeat('a',64),true),
                   ('{other_id}','harbor','ari','harbor-moxie','private.txt','b.txt',7,'input',repeat('b',64),true)""")
    path = "/workspaces/harbor/runs"
    payload = dict(agentId="harbor-moxie", kind="Chat", text="Read my attachment.",
                   requestId="chat-attachment-replay", attachmentIds=[file_id])
    def rejected(ids, status=400, **changes):
        try:
            api(path, {**payload, "requestId": str(uuid4()), "attachmentIds": ids, **changes})
        except HTTPError as err:
            assert err.code == status, f"Expected {status}, received {err.code}"
        else:
            raise AssertionError("Invalid attachment request was accepted")
    rejected([other_id])
    rejected([file_id, file_id])
    rejected([file_id], kind="Manual")
    sql(f"UPDATE analysis_files SET ready=false WHERE id='{file_id}'")
    rejected([file_id])
    sql(f"UPDATE analysis_files SET ready=true, kind='result' WHERE id='{file_id}'")
    rejected([file_id])
    sql(f"UPDATE analysis_files SET kind='input' WHERE id='{file_id}'")
    first = api(path, payload)
    turns = first["view"]["tenant"]["chats"]["harbor-moxie/jules"][-2:]
    assert [t["requestId"] for t in turns] == [payload["requestId"]] * 2
    assert turns[0]["attachments"] == [{"id":file_id, "kind":"input", "name":"notes.txt", "size":7}]
    assert not turns[1].get("attachments")
    # Deterministic model cannot inspect files. Its explanatory blocked turn still carries the correlation ID.
    assert first["result"]["run"]["status"] == "Blocked" and first["result"]["run"]["hold"] == 0
    sql(f"UPDATE analysis_files SET expires_at=now()-interval '1 second' WHERE id='{file_id}'")
    rejected([file_id])
    replay = api(path, payload)
    assert replay["result"]["duplicate"] and first["result"]["run"]["id"] == replay["result"]["run"]["id"]
    assert replay["view"]["tenant"]["chats"]["harbor-moxie/jules"][-2:] == turns
    rejected([other_id], 409, requestId=payload["requestId"])
    print("PASS scoped, confirmed chat attachments, correlated messages and idempotent replay after expiry")


def schedule_delivery(api, sql):
    base = "/workspaces/harbor"
    endpoint = base + "/agents/harbor-moxie/schedule"
    data = dict(revision=None, enabled=True, minutes=30, dailyAt=None)
    assert api(endpoint)["schedule"] is None
    try:
        api(endpoint, {**data, "minutes": 29})
    except HTTPError as err:
        assert err.code == 400
    else:
        raise AssertionError("Accepted schedule below 30 minutes")
    schedule = api(endpoint, data)["schedule"]
    assert schedule["enabled"] and schedule["minutes"] == 30 and not schedule["task"]
    agent = next(a for a in api(base)["tenant"]["agentList"] if a["id"] == "harbor-moxie")
    edit = dict(op="save_agent", agentId=agent["id"])
    active = next(v["config"] for v in agent["versions"] if v["number"] == agent["currentVersion"])
    published = dict(active, job="Daily briefing", instructions="Summarize the latest workspace briefing.")
    updated = api(base + "/commands", {**edit, "config":published, "publish":True})["view"]
    version = next(a["currentVersion"] for a in updated["tenant"]["agentList"] if a["id"] == agent["id"])
    api(base + "/commands", {**edit, "config":dict(published,instructions="Draft instructions only."), "publish":False})
    # Advance only this synthetic slot in the disposable restore database.
    sql("UPDATE agent_schedules SET next_at='2026-01-01 06:00:00Z' WHERE workspace='harbor' AND agent='harbor-moxie'")
    for _ in range(60):
        result = api(endpoint)["schedule"]
        if result["lastRun"]:
            break
        time.sleep(.2)
    receipt = next(r for r in api(base)["tenant"]["runs"] if r["id"] == result["lastRun"])
    assert receipt["kind"] == "Scheduled" and receipt["status"] == "Completed" and sum(receipt["charge"].values()) > 0
    assert receipt["version"] == version and receipt["title"] == published["job"]
    assert published["instructions"] in receipt["note"] and "Draft instructions only." not in receipt["note"]
    assert not receipt.get("privateAnalysis", False) and result["enabled"]
    api(base + "/commands", dict(op="rollback", agentId=agent["id"], version=agent["currentVersion"]))
    # A replay after the worker lost its acknowledgment must resolve to the same receipt.
    sql("UPDATE agent_schedules SET next_at='2026-01-01 06:00:00Z',last_run=NULL WHERE workspace='harbor' AND agent='harbor-moxie'")
    for _ in range(60):
        result = api(endpoint)["schedule"]
        if result["lastRun"]:
            break
        time.sleep(.2)
    assert result["lastRun"] == receipt["id"]
    assert len([r for r in api(base)["tenant"]["runs"] if r["kind"]=="Scheduled"]) == 1
    paused = api(endpoint, {**data,"revision":schedule["revision"],"enabled":False})["schedule"]
    assert not paused["enabled"]
    old = dict(data, enabled=False, revision=paused["revision"], task="Existing scheduled task")
    legacy = api(endpoint, old)["schedule"]
    retained = api(endpoint, {**data, "enabled":False, "revision":legacy["revision"]})["schedule"]
    assert retained["task"] == old["task"]
    cleared = api(endpoint, {**data, "enabled":False, "revision":retained["revision"], "task":""})["schedule"]
    assert not cleared["task"]
    print("PASS schedule uses latest published instructions, ignores draft, preserves legacy tasks and deduplicates retries after rollback")


def rehearsal(directory, env, container):
    restore(directory, container)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = dict(env, ALPHA_PORT=str(port), ALPHA_DATABASE_URL=env["ALPHA_DATABASE_URL"].rsplit("/", 1)[0] + "/" + RESTORED)
    origin = f"http://127.0.0.1:{port}/api"
    opener = build_opener(HTTPCookieProcessor(CookieJar()))

    def api(path, data=None):
        payload = json.dumps(data).encode() if data is not None else None
        with opener.open(Request(origin + path, data=payload, headers={"Content-Type": "application/json"}), timeout=15) as response:
            return json.load(response)

    def cli(op, data, succeeds=True):
        file = directory / "recovery-operator.json"
        file.write_text(json.dumps(data))
        result = subprocess.run([BINARY, op, file], env=env, capture_output=True, timeout=15)
        assert (result.returncode == 0) == succeeds, op

    def boot(mode="test"):
        proc = subprocess.Popen([BINARY], env=env, stdout=subprocess.DEVNULL)
        try:
            for _ in range(80):
                if proc.poll() is not None:
                    raise RuntimeError("Restore service exited")
                try:
                    if api("/ready").get("managedMode") == mode:
                        return proc
                except OSError:
                    pass
                time.sleep(.1)
            raise RuntimeError("Restore service never became ready")
        except BaseException:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=10)
            raise

    def sql(statement):
        return psql(container, RESTORED, statement)

    base = "/workspaces/harbor"
    grant = dict(workspace="harbor", request_id="restore-rehearsal", units=100, reason="Local restore QA fixture")
    cli("fund", grant)
    account = next(p for p in json.loads((directory / "accounts.json").read_text())["accounts"] if p["person"] == "jules")
    proc = boot()
    try:
        accounts = json.loads((directory / "accounts.json").read_text())["accounts"]
        north_owner = next(p for p in accounts if p["person"] == "camille")
        api("/auth/login", {"email": north_owner["email"], "password": north_owner["password"]})
        teammate = next(p for p in api("/workspaces/northstar")["tenant"]["people"] if p["invited"] and p["name"] == "New teammate")
        invitation = dict(workspace="northstar", email=teammate["email"], password=secrets.token_urlsafe(24))
        cli("provision", invitation)
        cli("provision", invitation, False)
        api("/auth/login", {"email": teammate["email"], "password": invitation["password"]})
        assert [w["id"] for w in api("/session")["workspaces"]] == ["northstar"]
        joined = api("/workspaces/northstar")
        assert joined["person"]["role"] == "Member" and joined["creditSummary"] is None
        assert joined["person"]["invited"] is False
        print("PASS restored pending invitation, manual activation and new member first sign-in")
        api("/auth/login", {"email": account["email"], "password": account["password"]})
        chat_attachments(api, sql)
        schedule_delivery(api, sql)
        before = api(base)["creditSummary"]
        # Pause only the disposable database's completion journal. The reservation has committed
        # when this trigger runs, so terminating the process tests a lost settlement transaction.
        sql("""CREATE FUNCTION hold_test_completion() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN IF NEW.workspace='harbor' AND NEW.status='Completed' THEN PERFORM pg_sleep(30); END IF; RETURN NEW; END $$;
               CREATE TRIGGER hold_test_completion BEFORE INSERT ON credit_journal FOR EACH ROW EXECUTE FUNCTION hold_test_completion()""")
        body = dict(agentId="harbor-moxie", requestId="interrupted-run", kind="Chat", text="Restore rehearsal")
        with ThreadPoolExecutor(max_workers=1) as pool:
            started = pool.submit(api, base + "/runs", body)
            for _ in range(50):
                if sql("SELECT count(*) FROM pg_stat_activity WHERE datname='rehearsal_restore' AND wait_event='PgSleep'") == "1":
                    break
                time.sleep(.05)
            else:
                raise AssertionError("Completion did not reach the controlled delay")
            run_id = sql("SELECT run_id FROM requests WHERE workspace='harbor' AND request_id='interrupted-run'")
            held = api(base)["creditSummary"]
            assert held["committed"] == before["committed"] + 28 and held["used"] == before["used"]
            proc.kill()
            proc.wait(timeout=10)
            try:
                started.result(timeout=10)
            except OSError:
                pass
            else:
                raise AssertionError("The interrupted browser request should have disconnected")

        # Release the parked disposable connection, then fast-forward only the stale-run age.
        sql("SELECT pg_cancel_backend(pid) FROM pg_stat_activity WHERE datname='rehearsal_restore' AND wait_event='PgSleep'")
        sql("DROP TRIGGER hold_test_completion ON credit_journal")
        sql("""UPDATE workspaces SET data=jsonb_set(data,'{runs}',(
               SELECT jsonb_agg(CASE WHEN r->>'status'='Running' THEN jsonb_set(r,'{at}',to_jsonb(now()-interval '3 minutes')) ELSE r END ORDER BY n)
               FROM jsonb_array_elements(data->'runs') WITH ORDINALITY AS a(r,n))) WHERE id='harbor'""")
        proc = boot()
        view = api(base)
        run = next(r for r in view["tenant"]["runs"] if r["id"] == run_id)
        assert run["status"] == "Uncertain" and run["hold"] == 28
        recovered_messages = [m for m in view["tenant"]["chats"]["harbor-moxie/jules"] if m.get("requestId") == body["requestId"]]
        assert [m["author"] for m in recovered_messages] == ["person", "agent"]
        assert recovered_messages[1]["runId"] == run_id
        replay = api(base + "/runs", body)["result"]
        assert replay["duplicate"] and replay["run"]["id"] == run_id and replay["run"]["hold"] == 28
        assert sql("SELECT count(*) FROM capture_outbox WHERE workspace='harbor'") == "0"
        assert view["creditSummary"] == held

        # Move this restored fixture past the end of its funded period.
        sql("UPDATE workspaces SET data=jsonb_set(data,'{periodEnd}',to_jsonb(now()-interval '1 minute')) WHERE id='harbor'")
        blocked = api(base + "/runs", {**body, "requestId": "expired-period"})["result"]["run"]
        assert blocked["status"] == "Blocked" and "period" in blocked["note"] and not any(blocked["charge"].values())
        renewal = {**grant, "request_id": "renewal", "start_new_period": True}
        cli("fund", {**grant, "request_id": "ordinary-expired-grant"}, False)
        cli("fund", renewal, False)
        receipt = dict(workspace="harbor", run_id=run_id, outcome="charged", llm_units=22,
                       tool_units=0, evidence="Controlled deterministic completion reached settlement before application interruption")
        cli("reconcile", receipt)
        cli("reconcile", receipt)
        settled = api(base)
        finished = next(r for r in settled["tenant"]["runs"] if r["id"] == run_id)
        assert finished["hold"] == 0 and finished["charge"]["llm"] == 22 and finished["status"] == "Completed"
        cli("fund", renewal)
        cli("fund", renewal)
        renewed = api(base)["creditSummary"]
        assert (renewed["available"], renewed["used"], renewed["committed"]) == (100, 0, 0)
        new_run = api(base + "/runs", {**body, "requestId": "after-renewal"})
        assert new_run["result"]["run"]["status"] == "Completed"
        assert new_run["view"]["creditSummary"]["available"] == 78
        assert api(base + "/runs", body)["result"]["run"]["id"] == run_id
        print("PASS interrupted settlement, restored sign-in, retained hold and replay, expired funding, single reconciliation and single renewal")

        config = json.loads(Path(env["ALPHA_CONFIG_FILE"]).read_text())
        private_config = directory / "restore-providers.json"
        env["ALPHA_CONFIG_FILE"] = str(private_config)
        old_card = dict(model=config["deepseek_model"], starts_at="2000-01-01T00:00:00Z", ends_at="2000-01-02T00:00:00Z",
                        cached_microusd_per_million=3000, uncached_microusd_per_million=150000, output_microusd_per_million=600000)
        for label, credential, card in [("missing-key", "", None), ("expired-rate", "isolated-test-placeholder", old_card)]:
            proc.send_signal(signal.SIGINT)
            proc.wait(timeout=15)
            private_config.write_text(json.dumps({**config, "managed_mode": "live", "deepseek_key": credential, "managed_rate_window": card}))
            proc = boot("live")
            assert api("/ready")["managedLiveReady"] is False
            view = api(base + "/runs", {**body, "requestId": label})
            assert view["result"]["run"]["status"] == "Blocked" and view["result"]["run"]["hold"] == 0
            assert view["view"]["creditSummary"] == new_run["view"]["creditSummary"]
        print("PASS missing managed credential and expired rate window block admission without new spend or holds")
    finally:
        if proc.poll() is None:
            proc.send_signal(signal.SIGINT)
            proc.wait(timeout=15)
