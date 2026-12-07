"""Opt-in local acceptance for an explicitly granted native public-data tool."""
import os
import uuid
import json
from pathlib import Path
from live_analysis_generic import Actor

PRIVATE = Path(__file__).resolve().parents[4] / "output/private/platform-alpha"

def main():
    if os.environ.get("SYDEKYKS_APP_TOOL_QA") != "1":
        raise SystemExit("Set SYDEKYKS_APP_TOOL_QA=1 to run the public-data test with QA Credits.")
    account = json.loads((PRIVATE / "generic-analysis-qa-owner.json").read_text())
    assert account["workspace"] == "generic-analysis-qa"
    owner = Actor(account["owner_email"], account["owner_password"])
    ws = "/workspaces/" + account["workspace"]
    link = ws + "/app-connections"
    status = next((c["status"] for c in owner.call(link)["items"] if c["slug"] == "hackernews"), None)
    if status != "ACTIVE":
        assert owner.call(link + "/hackernews/link", {})["status"] == "ACTIVE"
    slug = "HACKERNEWS_GET_MAX_ITEM_ID"
    name = "App access QA"
    agent = next((a for a in owner.call(ws)["tenant"]["agentList"] if a["draft"]["name"] == name), None)
    if not agent:
        new = owner.call(ws + "/commands", {"op":"create_agent", "template":"blank"})
        agent = next(a for a in new["view"]["tenant"]["agentList"] if a["id"] == new["result"])
    agent_id = agent["id"]
    grant = "hackernews/" + slug
    if grant not in agent.get("liveAppReads", []):
        config = {**agent["draft"], "name": name, "job": "Answer questions with evidence.", "instructions": "Use the tools available for the user's task.",
                  "perRun": 100, "monthly": 900, "catalogSelections": [{"toolkit":"hackernews", "kind":"tools", "slug":slug, "name":"Get Max Item ID"}]}
        published = owner.call(ws + "/commands", {"op":"save_agent", "agentId":agent_id, "config":config, "publish":True,"authorizeAppReads":True})
        assert grant in next(a for a in published["view"]["tenant"]["agentList"] if a["id"] == agent_id)["liveAppReads"]
    data = {"kind":"Chat","agentId":agent_id,"requestId":str(uuid.uuid4()),"text":"What is the current maximum item ID on Hacker News? Get the current value for me."}
    response = owner.call(ws + "/runs", data)
    run = response["result"]["run"]
    print(run["id"], run["status"], [(s["tool"],s["status"]) for s in run.get("analysisSteps",[])], run["note"][:400],flush=True)
    assert run["status"]=="Completed"
    assert slug not in run["note"] and "published_tools" not in run["note"], "The ordinary chat reply exposed tool diagnostics"
    steps=run["analysisSteps"]
    assert any(s["tool"]=="Check app access" and s["status"]=="Completed" for s in steps)
    result=next(s for s in steps if s["tool"]=="App tool · "+slug and s["status"]=="Completed")
    assert result["logId"] and result["appPrice"]["executed"] and result["appPrice"]["retailMicrousd"]==600
    replay=owner.call(ws+"/runs", data)
    assert replay["result"]["duplicate"] and replay["result"]["run"]["id"]==run["id"]
    assert replay["view"]["creditSummary"]["used"]==response["view"]["creditSummary"]["used"]
    print("PASS published grant, account scope, successful public-data execution, receipt, Credits and replay.")

if __name__=="__main__":
    main()
