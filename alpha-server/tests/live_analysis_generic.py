"""Opt-in paid local QA for general remote analysis, private Run now, and files created by tools."""
import csv
import http.cookiejar
import io
import json
import os
import secrets
import urllib.error
import urllib.request
import uuid

from manual_onboarding import BASE, run, setup_file


SLUG = "generic-analysis-qa"
WORKSPACE = "/workspaces/" + SLUG
AGENT_NAME = "General analysis QA"


class Actor:
    def __init__(self, email, password):
        self.client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.call("/auth/login", {"email": email, "password": password})

    def call(self, path, body=None):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(BASE + path, data=data, headers={"content-type": "application/json"})
        with self.client.open(req, timeout=300) as res:
            return json.load(res)


def fixture():
    owner_file = setup_file("generic-analysis-qa-owner.json", {
        "workspace": SLUG, "name": "Generic analysis QA", "plan": "Starter", "timezone": "UTC",
        "owner_name": "QA owner", "owner_email": "owner@generic-analysis-qa.example",
        "owner_password": secrets.token_urlsafe(32),
    })
    member_file = setup_file("generic-analysis-qa-member.json", {
        "workspace": SLUG, "email": "member@generic-analysis-qa.example", "password": secrets.token_urlsafe(32),
    })
    funding = setup_file("generic-analysis-qa-grant.json", {
        "workspace": SLUG, "request_id": "synthetic-analysis-qa-v1", "units": 300,
        "reason": "Repeatable synthetic remote analysis acceptance",
    })
    owner_data = json.loads(owner_file.read_text())
    member_data = json.loads(member_file.read_text())
    assert owner_data["workspace"] == member_data["workspace"] == json.loads(funding.read_text())["workspace"] == SLUG
    assert owner_data["owner_email"].endswith("@generic-analysis-qa.example")
    assert member_data["email"].endswith("@generic-analysis-qa.example")
    run("--create-workspace", owner_file)
    run("--fund", funding)
    owner = Actor(owner_data["owner_email"], owner_data["owner_password"])
    state = owner.call(WORKSPACE)
    participant = next((p for p in state["tenant"]["people"] if p["email"] == member_data["email"]), None)
    if participant is None:
        result = owner.call(WORKSPACE + "/commands", {
            "op": "invite", "name": "QA member", "role": "Member", "email": member_data["email"],
        })
        participant = next(p for p in result["view"]["tenant"]["people"] if p["email"] == member_data["email"])
    if participant.get("invited", False):
        run("--provision", member_file)
    member = Actor(member_data["email"], member_data["password"])
    agent = next((a for a in state["tenant"]["agentList"] if a["draft"]["name"] == AGENT_NAME), None)
    if not agent:
        result = owner.call(WORKSPACE + "/commands", {"op": "create_agent", "template": "blank"})
        agent = next(a for a in result["view"]["tenant"]["agentList"] if a["id"] == result["result"])
        config = {
            **agent["draft"], "name": AGENT_NAME, "job": "Answer user questions.",
            "instructions": "Use your available tools to perform the requested work and verify results.",
            "provider": "managed", "chatIds": [state["person"]["id"], participant["id"]], "perRun": 100,
            "monthly": 600,
        }
        published = owner.call(WORKSPACE + "/commands", {
            "op": "save_agent", "agentId": agent["id"], "config": config, "publish": True,
        })
        agent = next(a for a in published["view"]["tenant"]["agentList"] if a["id"] == agent["id"])
    assert agent["state"] == "Active" and agent["draft"]["template"] == "blank"
    assert agent["draft"]["provider"] == "managed" and agent["draft"]["sourceIds"] == []
    assert agent["draft"]["connectionId"] == "" and not agent["draft"]["allowDraft"]
    return owner, member, agent["id"]


def main():
    if os.environ.get("SYDEKYKS_LIVE_ANALYSIS_QA") != "1":
        raise SystemExit("Set SYDEKYKS_LIVE_ANALYSIS_QA=1 to run paid synthetic analysis acceptance.")
    os.umask(0o077)
    owner, member, agent_id = fixture()
    files_path = WORKSPACE + "/agents/" + agent_id + "/analysis/files"
    manifest = member.call(files_path)
    assert manifest["enabled"] and not any(f["kind"] == "input" for f in manifest["files"])
    initial = owner.call(WORKSPACE)["creditSummary"]
    initial_value = 1000 + secrets.randbelow(7000)
    steps = 63 + secrets.randbelow(21)
    filename = "sequence-" + uuid.uuid4().hex[:8] + ".csv"
    x = initial_value
    expected = []
    for step in range(1, steps + 1):
        x = (37 * x + 23) % 10007
        if step > steps - 5:
            expected.append((step, x))
    checksum = sum(value for _, value in expected)
    prompt = (
        f"Start from x_0 = {initial_value}. For steps 1 through {steps} inclusive compute "
        "x_n = (37*x_(n-1) + 23) modulo 10007. Use remote Python. In the first execution, create "
        f"{filename} containing exactly the final five rows with numeric columns step,value in ascending order. "
        "In a second, separate tool execution open the CSV you just created and sum its value column. "
        "Report that checksum and provide the downloadable CSV. Use only this prompt as input."
    )
    payload = {"agentId": agent_id, "kind": "Manual", "requestId": "generic-" + uuid.uuid4().hex, "text": prompt}
    reply = member.call(WORKSPACE + "/runs", payload)
    run_row = reply["result"]["run"]
    receipts = run_row.get("analysisSteps", [])
    print("Private Run now:", run_row["status"], [(s["tool"], s["status"]) for s in receipts],
          f"used {sum(run_row['charge'].values()) / 100:.2f} Credits", flush=True)
    assert run_row["status"] == "Completed" and run_row["hold"] == 0 and run_row["privateAnalysis"]
    model_steps = [s["usage"] for s in receipts if s["tool"] == "Model" and s["status"] == "Completed"]
    assert len(model_steps) >= 2 and all(u.get("reasoningEffort") == "high" for u in model_steps)
    assert run_row["modelUsage"]["reasoningEffort"] == "high"
    if all("reasoningTokens" in u for u in model_steps):
        assert sum(u["reasoningTokens"] for u in model_steps) == run_row["modelUsage"]["reasoningTokens"]
        assert all(0 <= u["reasoningTokens"] <= u["outputTokens"] for u in model_steps)
    python_steps = [s for s in receipts if s["tool"] in ("Remote Python", "Inspect file") and s["status"] == "Completed"]
    assert len(python_steps) >= 2, "Expected separate generation and readback executions."
    assert len({s.get("logId") for s in python_steps} - {None}) >= 2
    for step in python_steps:
        price = step["sandboxPrice"]
        assert price["executed"] and price["retailMicrousd"] > 0
        assert price["retailMicrousdPerCredit"] == 300_000 and "listMicrousd" not in price
    assert filename in python_steps[0]["files"] and filename in python_steps[-1]["files"]
    assert str(checksum) in run_row["note"].replace(",", ""), "Final reply did not report the calculated checksum."

    entry = next(f for f in member.call(files_path)["files"] if f["name"] == filename and f["kind"] == "result")
    download = member.call(files_path + "/" + entry["id"] + "/download")
    with urllib.request.urlopen(download["url"], timeout=30) as result:
        body = result.read(64 * 1024)
    assert len(body) == entry["size"]
    rows = csv.DictReader(io.StringIO(body.decode("utf-8-sig")))
    assert rows.fieldnames == ["step", "value"] and [(int(r["step"]), int(r["value"])) for r in rows] == expected
    assert any(r["id"] == run_row["id"] for r in member.call(WORKSPACE)["tenant"]["runs"])
    owner_state = owner.call(WORKSPACE)
    assert all(r["id"] != run_row["id"] for r in owner_state["tenant"]["runs"])
    assert all(f["id"] != entry["id"] for f in owner.call(files_path)["files"])
    try:
        owner.call(files_path + "/" + entry["id"] + "/download")
    except urllib.error.HTTPError as e:
        assert e.code == 404
    else:
        raise AssertionError("Another member could download a private artifact.")
    replay = member.call(WORKSPACE + "/runs", payload)["result"]
    assert replay["duplicate"] and replay["run"]["id"] == run_row["id"]
    assert replay["run"]["analysisSteps"] == receipts
    final = owner.call(WORKSPACE)["creditSummary"]
    assert final["used"] - initial["used"] == sum(run_row["charge"].values()) > 0
    assert final["committed"] == initial["committed"]
    print("PASS independently calculated sequence, artifact readback, private member/owner visibility, "
          "single execution and settled Credits.", flush=True)


if __name__ == "__main__":
    main()
