"""Acceptance check for concurrent, idempotent manual funding on the local alpha."""
import concurrent.futures
import http.cookiejar
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import urllib.request

SERVER = Path(__file__).resolve().parents[1]
PRIVATE = SERVER.parents[2] / "output/private/platform-alpha"
BASE = "http://127.0.0.1:4181/api"
SLUG = "release-acceptance"


def setup_file(name, data):
    path = PRIVATE / name
    try:
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except FileExistsError:
        if path.is_symlink() or path.stat().st_mode & 0o077:
            raise RuntimeError("Invalid private acceptance file")
    else:
        with os.fdopen(fd, "w") as file:
            json.dump(data, file)
    return path


def run(action, file, expect_success=True):
    result = subprocess.run([sys.executable, str(SERVER / "run-alpha.py"), "--no-build", action, str(file)],
                            capture_output=True, timeout=60)
    if (result.returncode == 0) != expect_success:
        raise RuntimeError(f"Unexpected result from {action}")


def main():
    os.umask(0o077)
    account = setup_file("qa-workspace.json", {
        "workspace": SLUG, "name": "Release acceptance", "plan": "Starter", "timezone": "Europe/Paris",
        "owner_name": "Alpha tester", "owner_email": "owner@acceptance.example", "owner_password": secrets.token_urlsafe(28)
    })
    terms = {"workspace": SLUG, "request_id": "qa-manual-funding-001", "units": 250, "reason": "Local acceptance grant"}
    funding = setup_file("qa-funding.json", terms)
    conflict = setup_file("qa-funding-conflict.json", {**terms, "units": 251})
    run("--create-workspace", account)
    run("--create-workspace", account)

    owner = json.loads(account.read_text())
    client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
    def api(path, body=None):
        request = urllib.request.Request(BASE + path, data=json.dumps(body).encode() if body is not None else None,
                                         headers={"Content-Type":"application/json"})
        with client.open(request, timeout=10) as res:
            return json.load(res)
    api("/auth/login", {"email":owner["owner_email"], "password":owner["owner_password"]})
    assert [a["id"] for a in api("/session")["workspaces"]] == [SLUG]
    before = api("/workspaces/" + SLUG)
    assert before["person"]["role"] == "Owner" and before["tenant"]["funded"] in (0,250)
    assert not before["tenant"]["agentList"]
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        results = [pool.submit(run, "--fund", funding) for _ in range(2)]
        for future in results:
            future.result()
    run("--fund", conflict, expect_success=False)
    after = api("/workspaces/" + SLUG)
    assert after["tenant"]["funded"] == 250
    assert after["creditSummary"]["available"] == 250
    assert after["creditSummary"]["committed"] == 0
    api("/auth/logout", {})
    print("PASS isolated onboarding, repeated setup, concurrent funding, conflicting receipt and 2.50-Credit balance")


if __name__ == "__main__":
    main()
