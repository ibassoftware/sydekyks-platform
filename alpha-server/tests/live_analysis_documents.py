"""Opt-in local live acceptance. Uses only the pre-provisioned workflow QA workspace."""
import hashlib
import http.cookiejar
import io
import json
import os
from pathlib import Path
import urllib.request
import uuid
import zipfile
from xml.sax.saxutils import escape

SERVER = Path(__file__).resolve().parents[1]
PRIVATE = SERVER.parents[2] / "output/private/platform-alpha"
ROOT = "http://127.0.0.1:4181/api"


def word_file(text):
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w", zipfile.ZIP_DEFLATED) as doc:
        doc.writestr("[Content_Types].xml", '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>')
        doc.writestr("_rels/.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        doc.writestr("word/document.xml", '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>' + escape(text) + '</w:t></w:r></w:p></w:body></w:document>')
    return stream.getvalue()


def pdf_file(text):
    assert all(c.isalnum() or c in " .-" for c in text)
    content = f"BT /F1 12 Tf 32 140 Td ({text}) Tj ET".encode() if text else b""
    objs = [b"<< /Type /Catalog /Pages 2 0 R >>", b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            f"<< /Length {len(content)} >>\nstream\n".encode() + content + b"\nendstream"]
    doc = bytearray(b"%PDF-1.4\n")
    offsets = []
    for number, obj in enumerate(objs, 1):
        offsets.append(len(doc))
        doc.extend(f"{number} 0 obj\n".encode() + obj + b"\nendobj\n")
    xref = len(doc)
    doc.extend(b"xref\n0 6\n0000000000 65535 f \n")
    for offset in offsets:
        doc.extend(f"{offset:010} 00000 n \n".encode())
    doc.extend(f"trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    return bytes(doc)


def main():
    if os.environ.get("SYDEKYKS_LIVE_ANALYSIS_QA") != "1":
        raise SystemExit("Set SYDEKYKS_LIVE_ANALYSIS_QA=1 to dispatch paid synthetic QA.")
    owner = json.loads((PRIVATE / "workflow-qa-owner.json").read_text())
    assert owner["workspace"] == "workflow-qa-20261129"
    client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
    def api(path, body=None):
        req = urllib.request.Request(ROOT + path, data=None if body is None else json.dumps(body).encode(),
                                     headers={"content-type":"application/json"})
        with client.open(req, timeout=260) as response:
            return json.load(response)
    api("/auth/login", {"email":owner["owner_email"], "password":owner["owner_password"]})
    ws = "/workspaces/" + owner["workspace"]
    state = api(ws)
    agent = next((a for a in state["tenant"]["agentList"] if a["draft"]["name"] == "Document analysis QA"), None)
    if agent is None:
        created = api(ws + "/commands", {"op":"create_agent","template":"blank"})
        agent = next(a for a in created["view"]["tenant"]["agentList"] if a["id"] == created["result"])
        config = {**agent["draft"], "name":"Document analysis QA", "job":"Answer questions and perform analysis.",
                  "instructions":"Use the available tools and the user’s provided materials to answer accurately.",
                  "perRun":60, "monthly":500}
        api(ws + "/commands", {"op":"save_agent","agentId":agent["id"],"config":config,"publish":True})
    folder = ws + "/agents/" + agent["id"] + "/analysis"
    suffix = uuid.uuid4().hex[:6]
    def upload(name, data):
        grant = api(folder + "/upload", {"name":name, "size":len(data),"sha256":hashlib.sha256(data).hexdigest()})
        req = urllib.request.Request(grant["uploadUrl"], method="PUT", data=data)
        with urllib.request.urlopen(req, timeout=35) as response:
            assert response.status in (200, 201, 204)
        api(folder+"/files/"+grant["id"]+"/confirm", {})
        return name
    code1, code2 = "RIVER-" + uuid.uuid4().hex[:5].upper(), "OLIVE-" + uuid.uuid4().hex[:5].upper()
    doc = upload("brief-"+suffix+".docx", word_file("The dispatch token is "+code1+"."))
    pdf = upload("invoice-"+suffix+".pdf", pdf_file("The audit token is "+code2+"."))
    blank = upload("scan-"+suffix+".pdf", pdf_file(""))
    print("PASS Word, text PDF and image-only equivalent accepted and confirmed.", flush=True)
    def chat(prompt):
        payload = {"kind":"Chat", "agentId":agent["id"], "requestId":"doc-qa-"+uuid.uuid4().hex, "text":prompt}
        before = api(ws)["creditSummary"]
        reply = api(ws+"/runs", payload)
        run = reply["result"]["run"]
        steps = [(s["tool"],s["status"]) for s in run.get("analysisSteps",[])]
        total = sum(run["charge"].values())
        print(run["status"], steps, f"{total/100:.2f} Credits", run["note"][:350], flush=True)
        assert run["hold"] == 0 and run["status"] == "Completed"
        replay = api(ws+"/runs", payload)
        assert replay["result"]["duplicate"] and replay["result"]["run"]["id"] == run["id"]
        after = replay["view"]["creditSummary"]
        assert after == reply["view"]["creditSummary"] and after["used"] - before["used"] == total
        return run
    result = chat(f"Read {doc} and {pdf}. Report the dispatch token from Word and the audit token from the PDF.")
    assert code1 in result["note"] and code2 in result["note"]
    reads = {name for s in result["analysisSteps"] if s["tool"] in ("Inspect file","Remote Python") and s["status"]=="Completed" for name in s.get("files", [])}
    assert {doc, pdf} <= reads, "The receipts must confirm that both files were read."
    result = chat(f"Try reading {blank}. If it has no extractable text, tell me plainly.")
    assert any(s["tool"] in ("Inspect file","Remote Python") and s["status"]=="Failed" and blank in s.get("files",[]) for s in result["analysisSteps"])
    assert any(x in result["note"].lower() for x in ("no extractable","no text","scanned","searchable","empty","no readable","no selectable"))
    result = chat("Use tool discovery to check which analysis capabilities are available in this conversation. Can you send an email from it?")
    assert any(s["tool"]=="Tool discovery" and (s["status"]=="Reused" or s["status"]=="Completed" and s.get("logId")) for s in result["analysisSteps"])
    print("PASS cross-format extraction, unreadable PDF, discovery, repeat receipts and Credit ledger.", flush=True)


if __name__ == "__main__":
    main()
