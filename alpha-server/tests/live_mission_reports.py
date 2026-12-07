"""Opt-in live model test using synthetic events in the dedicated local QA workspace."""
import json
import os
import uuid

from live_analysis_generic import Actor, SLUG, WORKSPACE
from manual_onboarding import PRIVATE

NAME = "Mission report QA"
RULE = ("Review the operator's synthetic logistics updates. File a mission report only if a missed "
        "pickup puts a delivery at risk. Say what happened, why it matters and what the manager can do. "
        "A routine on-time pickup needs only a short acknowledgment. Use only the supplied facts.")
EXCEPTION = ("QA exercise. The carrier confirmed it missed today's pickup for order QA-42. "
             "Tomorrow's delivery is at risk. The manager can book a replacement pickup by 16:00.")


def create_agent(owner, member):
    state = owner.call(WORKSPACE)
    agent = next((a for a in state["tenant"]["agentList"] if a["draft"]["name"] == NAME), None)
    if not agent:
        result = owner.call(WORKSPACE + "/commands", {"op": "create_agent", "template": "blank"})
        agent = next(a for a in result["view"]["tenant"]["agentList"] if a["id"] == result["result"])
    config = {**agent["draft"], "name": NAME, "job": "Review shipment updates.",
              "instructions": RULE, "chatIds": [state["person"]["id"], member.call(WORKSPACE)["person"]["id"]],
              "perRun": 100, "monthly": 900, "provider": "managed"}
    if not agent["currentVersion"] or agent["draft"] != config:
        owner.call(WORKSPACE + "/commands", {"op": "save_agent", "agentId": agent["id"], "config": config, "publish": True})
    return agent["id"]


def main():
    if os.environ.get("SYDEKYKS_MISSION_REPORT_QA") != "1":
        raise SystemExit("Set SYDEKYKS_MISSION_REPORT_QA=1 to run the local QA workspace test.")
    oa = json.loads((PRIVATE / "generic-analysis-qa-owner.json").read_text())
    ma = json.loads((PRIVATE / "generic-analysis-qa-member.json").read_text())
    assert oa["workspace"] == ma["workspace"] == SLUG
    owner = Actor(oa["owner_email"], oa["owner_password"])
    member = Actor(ma["email"], ma["password"])
    agent = create_agent(owner, member)
    data = {"kind": "Chat", "agentId": agent, "text": EXCEPTION, "requestId": str(uuid.uuid4())}
    answer = member.call(WORKSPACE + "/runs", data)
    run = answer["result"]["run"]
    assert run["status"] == "Completed", run["status"]
    assert sum(s["tool"] == "Create mission report" for s in run["analysisSteps"]) == 1
    reports = [r for r in answer["view"]["missionReports"] if r["runId"] == run["id"]]
    assert len(reports) == 1 and reports[0]["outcome"] and reports[0]["impact"] and reports[0]["nextAction"]
    replay = member.call(WORKSPACE + "/runs", data)
    assert replay["result"]["duplicate"] and len([r for r in replay["view"]["missionReports"] if r["runId"] == run["id"]]) == 1
    manager = owner.call(WORKSPACE)
    assert reports[0] in manager["missionReports"] and not any(r["id"] == run["id"] for r in manager["tenant"]["runs"])
    print("PASS manager report, private receipt, and duplicate replay:", run["id"], flush=True)
    calm = member.call(WORKSPACE + "/runs", {**data, "text": "QA update. Order QA-43 was picked up on time. No delays or decisions needed.", "requestId": str(uuid.uuid4())})
    ordinary = calm["result"]["run"]
    assert ordinary["status"] == "Completed"
    assert all(s["tool"] != "Create mission report" for s in ordinary["analysisSteps"])
    assert all(r["runId"] != ordinary["id"] for r in calm["view"]["missionReports"])
    print("PASS routine run with receipt only:", ordinary["id"], flush=True)


if __name__ == "__main__":
    main()
