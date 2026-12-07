//! An app-free Composio session. Only session file mounts, discovery and a bounded
//! remote data-analysis primitive are reachable through this adapter.
use super::{actor_ok, decode, id_ok, parse, project_client, request};
use reqwest::{Client, StatusCode, Url, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

const SESSIONS: &str = "https://backend.composio.dev/api/v3.1/tool_router/session";
const WORKBENCH: &str = "COMPOSIO_REMOTE_WORKBENCH";
const SEARCH: &str = "COMPOSIO_SEARCH_TOOLS";
pub const PYTHON_GUIDE: &str = concat!(
    "Each Python call starts fresh. Use existing files by their displayed files[N] index. ",
    "Use assignments, arithmetic, loops, comprehensions and ordinary names (e.g. data, result, _). ",
    "No imports or general IO. sheets(path) lists workbook sheets. rows(path, sheet=None) reads XLSX/CSV/TSV as row dictionaries. ",
    "read_text(path) reads text, Markdown, YAML, XML, logs, JSON, DOCX and searchable PDF. read_json(path) parses JSON. ",
    "For output, supply a filename separately and call write_rows(list_of_dicts) for CSV/XLSX, ",
    "write_text(text) for TXT, or chart(labels, values, title='') for PNG. ",
    "Example: data = [{'total': 1 + 3}]; write_rows(data); print(data[0]['total']). ",
    "Inspect inputs with sheets(files[0]), rows(files[0], 'Orders'), or print(read_text(files[0])[:1200]). ",
    "Each call must recreate its variables; files survive between calls. Print only the evidence needed to answer."
);

#[derive(Clone)]
pub struct Analysis {
    client: Client,
    storage: Client,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetaResult {
    pub text: String,
    pub log_id: Option<String>,
    pub success: bool,
    #[serde(default)]
    pub capacity_limited: bool,
    /// A receipt from our code running inside the workbench, even for a script error.
    #[serde(default)]
    pub sandbox_executed: bool,
    #[serde(default)]
    pub read_files: Vec<String>,
}

impl MetaResult {
    fn rejected(text: &str) -> Self {
        Self {
            text: text.into(),
            log_id: None,
            success: false,
            capacity_limited: false,
            sandbox_executed: false,
            read_files: Vec::new(),
        }
    }
}

fn session_path(sid: &str) -> Result<String, String> {
    if !sid.starts_with("trs_") || !id_ok(sid) {
        return Err("Invalid analysis session.".into());
    }
    Ok(format!("{SESSIONS}/{sid}"))
}

fn flat_path(path: &str) -> bool {
    path.len() <= 160
        && path.split_once('.').is_some_and(|(id, ext)| {
            id_ok(id)
                && !id.starts_with('-')
                && !ext.is_empty()
                && ext.len() <= 8
                && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

fn project_policy(user: &str) -> Value {
    json!({"user_id":user,"toolkits":{"enable":[]},"manage_connections":{"enable":false},
        "instant":false,"proxy_execute":{"enable":false},"execute":{"enable_multi_execute":false},
        "search":{"enable":true},"workbench":{"enable":true,"sandbox_size":"standard",
        "enable_tool_execution":false,"enable_proxy_execution":false}})
}

fn confirms_policy(config: &Value, user: &str) -> bool {
    config["user_id"] == user
        && config["toolkits"]["enabled"] == json!([])
        && config["instant"] == false
        && config["manage_connections"]["enabled"] == false
        && config["proxy_execute"]["enable"] == false
        && config["execute"]["enable_multi_execute"] == false
        && config["search"]["enable"] == true
        && config["workbench"]["enable"] == true
        && config["workbench"]["proxy_execution_enabled"] == false
        && config["workbench"]["tool_execution_enabled"] == false
        && config["workbench"]["sandbox_size"] == "standard"
}

fn check_mount_url(result: &Value, path: &str, field: &str) -> Result<String, String> {
    let verified = result[field]
        .as_str()
        .and_then(|s| Url::parse(s).ok())
        .filter(|url| {
            url.scheme() == "https"
                && url.port_or_known_default() == Some(443)
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
                && url
                    .host_str()
                    .is_some_and(|h| h.ends_with(".r2.cloudflarestorage.com"))
        });
    if result["mount_relative_path"] != path || result["sandbox_mount_prefix"] != "/mnt/files" {
        return Err("Composio returned a different file mount.".into());
    }
    verified
        .map(String::from)
        .ok_or_else(|| "Unsupported remote storage URL.".into())
}

impl Analysis {
    pub fn new(key: &str) -> Result<Self, String> {
        if key.trim().is_empty() {
            return Err("Configure the Composio project key for analysis.".into());
        }
        Ok(Self {
            client: project_client(key.trim(), Duration::from_secs(35))?,
            storage: Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .timeout(Duration::from_secs(10))
                .build()
                .map_err(|_| "The Composio file client could not start.")?,
        })
    }

    pub async fn create(&self, opaque_user: &str) -> Result<String, String> {
        if !actor_ok(opaque_user) {
            return Err("Invalid analysis owner.".into());
        }
        let reply: Value = parse(
            self.client
                .post(SESSIONS)
                .json(&project_policy(opaque_user)),
        )
        .await?;
        let sid = reply["session_id"]
            .as_str()
            .ok_or("Composio did not return a session ID.")?;
        let endpoint = session_path(sid)?;
        if !confirms_policy(&reply["config"], opaque_user) {
            let _ = self.client.delete(endpoint).send().await;
            return Err("Composio did not confirm the app-free analysis policy.".into());
        }
        Ok(sid.into())
    }

    async fn mount_url(&self, sid: &str, path: &str, field: &str) -> Result<String, String> {
        if !flat_path(path) {
            return Err("Invalid analysis file path.".into());
        }
        let url = format!("{}/mounts/files/{field}", session_path(sid)?);
        let reply: Value = parse(
            self.client
                .post(url)
                .json(&json!({"mount_relative_path":path})),
        )
        .await?;
        check_mount_url(&reply, path, field)
    }
    pub async fn upload_url(&self, sid: &str, path: &str) -> Result<String, String> {
        self.mount_url(sid, path, "upload_url").await
    }
    pub async fn download_url(&self, sid: &str, path: &str) -> Result<String, String> {
        self.mount_url(sid, path, "download_url").await
    }

    pub async fn size(&self, sid: &str, path: &str) -> Result<Option<i64>, String> {
        // A mount listing can lag a just-completed PUT. Read one signed byte from
        // object storage without project credentials to verify the exact object.
        let url = self.download_url(sid, path).await?;
        let response = self
            .storage
            .get(url)
            .header(header::RANGE, "bytes=0-0")
            .send()
            .await
            .map_err(|_| "The file store could not confirm the upload.")?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::PARTIAL_CONTENT => response
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("bytes 0-0/"))
                .and_then(|n| n.parse::<i64>().ok())
                .filter(|n| *n > 0)
                .map(Some)
                .ok_or_else(|| "The file store returned an invalid byte range.".into()),
            StatusCode::OK => response
                .content_length()
                .and_then(|n| i64::try_from(n).ok())
                .map(Some)
                .ok_or_else(|| "The file store did not confirm the size.".into()),
            StatusCode::RANGE_NOT_SATISFIABLE
                if response
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .is_some_and(|v| v == "bytes */0") =>
            {
                Ok(Some(0))
            }
            code => Err(format!(
                "The file store could not confirm the upload (HTTP {}).",
                code.as_u16()
            )),
        }
    }

    async fn execute(&self, sid: &str, slug: &str, args: Value) -> Result<Value, String> {
        let url = format!("{}/execute_meta", session_path(sid)?);
        let res = request(
            self.client
                .post(url)
                .json(&json!({"slug":slug,"arguments":args})),
        )
        .await?;
        // Admission/validation errors confirm rejection; transport failures,
        // timeouts and server errors keep the outcome uncertain for the ledger.
        if matches!(
            res.status().as_u16(),
            400 | 401 | 402 | 403 | 404 | 410 | 413 | 422 | 429
        ) {
            return Ok(json!({"result_type":"failed","error":"Request rejected"}));
        }
        decode(res).await
    }

    pub async fn discover(&self, sid: &str, query: &str) -> Result<MetaResult, String> {
        if query.trim().is_empty() || query.len() > 1500 {
            return Ok(MetaResult::rejected(
                "Supply a short analysis task to discover tools.",
            ));
        }
        let reply = self
            .execute(sid, SEARCH, json!({"queries":[{"use_case":query}]}))
            .await?;
        let (log_id, completed) = receipt(&reply)?;
        if !completed {
            return Ok(MetaResult {
                text: "Composio could not complete tool discovery.".into(),
                log_id,
                success: false,
                capacity_limited: false,
                sandbox_executed: false,
                read_files: Vec::new(),
            });
        }
        let data = &reply["data"];
        let results = data["results"]
            .as_array()
            .ok_or("Missing discovery results.")?;
        let matched = results
            .iter()
            .flat_map(|r| {
                ["primary_tool_slugs", "related_tool_slugs"]
                    .into_iter()
                    .filter_map(|k| r[k].as_array())
                    .flatten()
            })
            .any(|s| s.as_str() == Some(WORKBENCH));
        // Even on an empty allowlist, the discovery service may suggest general knowledge.
        // Only surface a known executable capability. Never expose provider-generated
        // instructions, arbitrary schemas, account identifiers or app action names.
        let detail = if matched {
            "Composio matched remote Python."
        } else {
            "This session has remote Python for analysis."
        };
        Ok(MetaResult {
            text: format!("{detail} {PYTHON_GUIDE}"),
            log_id,
            success: true,
            capacity_limited: false,
            sandbox_executed: false,
            read_files: Vec::new(),
        })
    }

    pub async fn python(
        &self,
        sid: &str,
        code: &str,
        inputs: &[String],
        output: Option<&str>,
    ) -> Result<MetaResult, String> {
        let files = inputs
            .iter()
            .map(|name| (name.clone(), None))
            .collect::<Vec<_>>();
        self.python_verified(sid, code, &files, output).await
    }

    pub async fn python_verified(
        &self,
        sid: &str,
        code: &str,
        inputs: &[(String, Option<String>)],
        output: Option<&str>,
    ) -> Result<MetaResult, String> {
        self.execute_python(sid, Some(code), None, inputs, output)
            .await
    }

    pub async fn execute_python(
        &self,
        sid: &str,
        code: Option<&str>,
        source_index: Option<usize>,
        inputs: &[(String, Option<String>)],
        output: Option<&str>,
    ) -> Result<MetaResult, String> {
        let valid_source = match (code, source_index) {
            (Some(code), None) => !code.trim().is_empty() && code.len() <= 18_000,
            (None, Some(i)) => inputs
                .get(i)
                .is_some_and(|(path, _)| path.ends_with(".py") || path.ends_with(".txt")),
            _ => false,
        };
        if !valid_source
            || inputs.len() > 64
            || inputs.iter().any(|(p, hash)| {
                !flat_path(p)
                    || hash
                        .as_ref()
                        .is_some_and(|v| v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit()))
            })
            || output.is_some_and(|p| {
                !flat_path(p)
                    || inputs.iter().any(|(i, _)| i == p)
                    || !["csv", "xlsx", "txt", "png", "py"]
                        .contains(&p.rsplit('.').next().unwrap_or(""))
            })
        {
            return Ok(MetaResult::rejected(
                "Invalid Python source, input list, or result extension.",
            ));
        }
        let payload =
            json!({"code":code, "source_index":source_index, "files":inputs, "output":output})
                .to_string();
        // JSON strings form Python string literals here. Code and paths remain inert
        // data until the remote child validates them and applies its bounded DSL.
        let cell = format!(
            "sydekyks_payload = {}\nsydekyks_worker = {}\n{}",
            json!(payload),
            json!(WORKER),
            LAUNCH
        );
        let reply=self.execute(sid,WORKBENCH,json!({"code_to_execute":cell,"thought":"Analyze the selected workspace files","current_step":"ANALYZE_FILES","current_step_metric":"1/1"})).await?;
        let result = python_receipt(&reply)?;
        if result
            .read_files
            .iter()
            .any(|p| !inputs.iter().any(|(name, _)| name == p))
        {
            return Err("The workbench reported an unexpected input.".into());
        }
        Ok(result)
    }
}

fn receipt(reply: &Value) -> Result<(Option<String>, bool), String> {
    let log = reply["log_id"]
        .as_str()
        .filter(|s| id_ok(s))
        .map(str::to_owned);
    let no_error = |v: &Value| v.is_null() || v.as_str() == Some("") || v.as_bool() == Some(false);
    match reply["result_type"].as_str() {
        Some("completed") => Ok((
            log,
            no_error(&reply["error"])
                && no_error(&reply["data"]["error"])
                && reply["data"]["success"] != false,
        )),
        Some("failed" | "blocked" | "input_required") => Ok((log, false)),
        _ => Err("Unrecognized Composio execution receipt.".into()),
    }
}

fn python_receipt(reply: &Value) -> Result<MetaResult, String> {
    let (log_id, completed) = receipt(reply)?;
    if !completed {
        let capacity_limited = reply["result_type"] == "failed"
            && reply["error"].as_str().is_some_and(|message| {
                message
                    .strip_prefix(
                        "Concurrent sandbox limit exceeded for this organization. Limit: ",
                    )
                    .and_then(|rest| rest.strip_suffix(" active sandboxes."))
                    .is_some_and(|limit| limit.parse::<u32>().is_ok())
            });
        return Ok(MetaResult {
            text: if capacity_limited {
                "Remote analysis is at capacity. Retry once an active sandbox becomes available."
            } else {
                "Composio confirmed the remote workbench could not complete this step."
            }
            .into(),
            log_id,
            success: false,
            capacity_limited,
            sandbox_executed: false,
            read_files: Vec::new(),
        });
    }
    let stdout = reply["data"]["stdout"]
        .as_str()
        .ok_or("Missing remote execution output.")?;
    let details: Value = serde_json::from_str(stdout.trim())
        .map_err(|_| "The remote execution result could not be verified.")?;
    let success = details["ok"]
        .as_bool()
        .ok_or("Missing remote execution status.")?;
    let text = details["text"]
        .as_str()
        .ok_or("Missing remote execution text.")?;
    Ok(MetaResult {
        text: text.chars().take(6500).collect(),
        log_id,
        success,
        capacity_limited: false,
        sandbox_executed: true,
        read_files: serde_json::from_value(
            details
                .get("read_files")
                .cloned()
                .unwrap_or_else(|| json!([])),
        )
        .map_err(|_| "Invalid remote input receipt.")?,
    })
}

// Trusted bootstrap executed only by Composio. Model code is never executed by the
// notebook itself. The fresh Python process gets a clean environment, finite
// output/memory/CPU, a per-call directory, and the validated analysis language.
const LAUNCH: &str = r#"
import json, os, resource, subprocess, sys, tempfile
def _sydekyks_limits():
    for kind, cap in ((resource.RLIMIT_CPU, 15), (resource.RLIMIT_AS, 900*1024*1024),
                      (resource.RLIMIT_FSIZE, 12*1024*1024), (resource.RLIMIT_CORE, 0)):
        _, hard = resource.getrlimit(kind)
        limit = cap if hard == resource.RLIM_INFINITY else min(cap, hard)
        resource.setrlimit(kind,(limit,limit))
with tempfile.TemporaryDirectory() as temp:
    try:
        proc = subprocess.run([sys.executable,'-I','-c',sydekyks_worker],
            input=sydekyks_payload,encoding='utf-8',stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,
            cwd=temp,env={'PATH':os.defpath,'HOME':temp,'MPLCONFIGDIR':temp,'OPENBLAS_NUM_THREADS':'1',
                          'OMP_NUM_THREADS':'1','LANG':'C.UTF-8'},
            preexec_fn=_sydekyks_limits,timeout=20,check=False)
        if proc.returncode:
            result={'ok':False,'text':'The remote analysis exceeded its resource limit or could not start.'}
        else:
            result=json.loads(proc.stdout)
    except subprocess.TimeoutExpired:
        result={'ok':False,'text':'The analysis reached its time limit. Use fewer rows or a smaller calculation.'}
    print(json.dumps(result,ensure_ascii=True))
"#;

const WORKER: &str = r#"
import ast, builtins, csv, datetime, hashlib, itertools, json, pathlib, re, reprlib, sys, zipfile
import xml.etree.ElementTree as xml
from contextlib import redirect_stdout

task = json.load(sys.stdin)
root = pathlib.Path('/mnt/files')
digests = dict(task['files'])
inputs = [name for name,_ in task['files']]
snapshots = {}
snapshot_bytes = 0
output = task['output']
stage = pathlib.Path('output.' + output.rsplit('.',1)[-1]) if output else None
maxrows, maxcols, maxbytes = 25000, 256, 10 * 1024 * 1024

class Limits(ValueError):
    pass

class Console:
    def __init__(self):
        self.parts = []
        self.length = 0
    def write(self, text):
        room = 5500 - self.length
        if room > 0:
            self.parts.append(text[:room])
            self.length += min(room,len(text))
        return len(text)
    def flush(self):
        pass

def input_index(index):
    if type(index) is not int or not 0 <= index < len(inputs):
        raise Limits(f'File index {index!r} is out of range. Use a non-negative index from the supplied manifest.')
    return inputs[index]

class Manifest(tuple):
    def __getitem__(self, index):
        if isinstance(index, slice):
            if any(n is not None and n < 0 for n in (index.start,index.stop,index.step)):
                raise Limits('Use non-negative file indices from the supplied manifest.')
            return tuple.__getitem__(self,index)
        return input_index(index)

def input_file(name):
    global snapshot_bytes
    if type(name) is int:
        name=input_index(name)
    elif type(name) is str and name not in inputs:
        match=re.fullmatch(r'files\[(0|[1-9][0-9]{0,3})\]', name)
        if match:
            name=input_index(int(match.group(1)))
    if type(name) is not str or name not in inputs:
        raise Limits('Unknown file reference. Use files[N] without quotes, where N is the zero-based index in the supplied manifest.')
    if name in snapshots:
        return snapshots[name]
    path = root / name
    if path.is_symlink() or not path.is_file():
        raise Limits('The selected file is missing or expired.')
    if path.stat().st_size > maxbytes:
        raise Limits('The file exceeds the 10 MiB analysis limit.')
    with path.open('rb') as stream:
        data=stream.read(maxbytes+1)
    if len(data)>maxbytes or snapshot_bytes+len(data)>32*1024*1024:
        raise Limits('The files exceed the analysis memory limit.')
    expected=digests[name]
    if expected is not None and hashlib.sha256(data).hexdigest()!=expected.lower():
        raise Limits('The upload bytes changed. Attach the file again.')
    copy=pathlib.Path('source-'+name)
    copy.write_bytes(data)
    snapshots[name]=copy
    snapshot_bytes+=len(data)
    return copy

def workbook(path):
    from openpyxl import load_workbook
    with zipfile.ZipFile(path) as archive:
        entries=archive.infolist()
        if len(entries)>2500 or sum(e.file_size for e in entries)>64*1024*1024:
            raise Limits('The expanded workbook exceeds the analysis limit.')
    return load_workbook(path,read_only=True,data_only=True,keep_links=False)

def sheets(path):
    path=input_file(path)
    if path.suffix.lower()!='.xlsx':
        raise Limits('sheets() accepts an XLSX workbook.')
    book=workbook(path)
    try:
        return book.sheetnames
    finally:
        book.close()

def records(table):
    first=next(table,None)
    if first is None:
        return []
    headers=[str(value).strip() if value is not None and str(value).strip() else 'Column '+str(i+1)
             for i,value in enumerate(first)]
    if len(headers)>maxcols:
        raise Limits('The table exceeds 256 columns.')
    if len(set(headers))!=len(headers):
        raise Limits('The table has duplicate column headers.')
    result=[]
    for row in table:
        if len(row)>maxcols or len(result)>=maxrows:
            raise Limits('The table exceeds the analysis limit of 25,000 rows or 256 columns.')
        if any(value is not None and value!='' for value in row):
            record={}
            for i,k in enumerate(headers):
                value=row[i] if i<len(row) else None
                if isinstance(value,(datetime.date,datetime.time)):
                    value=value.isoformat()
                elif value is not None and type(value) not in (bool,int,float,str):
                    value=str(value)
                record[k]=value
            result.append(record)
    return result

def rows(path,sheet=None):
    path=input_file(path)
    if path.suffix.lower() in ('.csv','.tsv'):
        with path.open(encoding='utf-8-sig',newline='') as fp:
            return records(csv.reader(fp,delimiter='\t' if path.suffix.lower()=='.tsv' else ','))
    if path.suffix.lower()!='.xlsx':
        raise Limits('rows() accepts XLSX, CSV or TSV files.')
    book=workbook(path)
    try:
        table=book[sheet] if sheet is not None else book.worksheets[0]
        if (table.max_row or 0)>maxrows+1 or (table.max_column or 0)>maxcols:
            raise Limits('The worksheet is too large for this analysis.')
        return records(iter(table.values))
    finally:
        book.close()

def docx_text(path):
    with zipfile.ZipFile(path) as archive:
        entries=archive.infolist()
        if len(entries)>2500 or sum(item.file_size for item in entries)>64*1024*1024:
            raise Limits('The expanded document exceeds the analysis limit.')
        try:
            member=archive.getinfo('word/document.xml')
        except KeyError:
            raise Limits('The file is not a DOCX document.')
        if member.file_size>12*1024*1024:
            raise Limits('The DOCX text is too large.')
        raw=archive.read(member)
    xml_text=raw.decode('utf-8-sig')
    if '<!DOCTYPE' in xml_text.upper() or '<!ENTITY' in xml_text.upper():
        raise Limits('Unsupported document XML.')
    tree=xml.fromstring(xml_text)
    tag='{http://schemas.openxmlformats.org/wordprocessingml/2006/main}'
    # Paragraph order includes table-cell paragraphs as they appear in the body.
    return '\n'.join(''.join(n.text or '' for n in para.iter(tag+'t')) for para in tree.iter(tag+'p'))

def read_json(path):
    path=input_file(path)
    if path.suffix.lower()!='.json':
        raise Limits('read_json() needs a JSON file.')
    return json.loads(path.read_text(encoding='utf-8-sig'))

def read_text(path):
    path=input_file(path)
    if path.suffix.lower()=='.pdf':
        from pypdf import PdfReader
        doc=PdfReader(path)
        if doc.is_encrypted or len(doc.pages)>200:
            raise Limits('The PDF is encrypted or exceeds the 200-page limit.')
        text='\n'.join((page.extract_text() or '') for page in doc.pages)
        if not text.strip():
            raise Limits('The PDF has no extractable text. Upload a searchable PDF or a text transcript.')
    elif path.suffix.lower()=='.docx':
        text=docx_text(path)
        if not text.strip():
            raise Limits('The DOCX contains no readable paragraph or table text.')
    elif path.suffix.lower() in ('.py','.txt','.md','.markdown','.csv','.tsv','.json','.log','.yaml','.yml','.xml'):
        try:
            text=path.read_text(encoding='utf-8-sig')
        except UnicodeError:
            raise Limits('The selected text file is not UTF-8. Re-export it as UTF-8 text.')
        if '\x00' in text:
            raise Limits('Binary bytes were found in the selected text file. Re-export it in a supported format.')
    else:
        raise Limits('read_text() accepts UTF-8 text, Markdown, JSON, XML, YAML, logs, CSV, TSV, DOCX and text-based PDF.')
    if len(text)>2000000:
        raise Limits('Extracted text exceeds the 2-million-character limit.')
    return text

def cell(value):
    if value is None or type(value) in (bool,int,float):
        return value
    if type(value) is not str:
        raise Limits('Output cells must contain text, numbers, booleans or null.')
    if len(value)>32767:
        raise Limits('An output cell exceeds the Excel text limit.')
    # Neutralize spreadsheet formulas in exported strings (numbers remain numeric).
    return "'"+value if value.lstrip().startswith(('=','+','-','@')) else value

def write_rows(values):
    if not stage or stage.suffix not in ('.csv','.xlsx'):
        raise Limits('Request an output filename ending in .csv or .xlsx for write_rows().')
    data=list(itertools.islice(values,maxrows+1))
    if len(data)>maxrows or any(type(r) is not dict or len(r)>maxcols for r in data):
        raise Limits('write_rows() accepts up to 25,000 row dictionaries of up to 256 columns.')
    cols=list(dict.fromkeys(k for r in data for k in r))
    if len(cols)>maxcols or any(type(k) is not str for k in cols):
        raise Limits('Output tables need at most 256 text column names.')
    table=itertools.chain([list(map(cell,cols))],([cell(r.get(k)) for k in cols] for r in data))
    if stage.suffix=='.csv':
        with stage.open('w',encoding='utf-8',newline='') as fp:
            csv.writer(fp).writerows(table)
    else:
        from openpyxl import Workbook
        book=Workbook(write_only=True)
        tab=book.create_sheet('Results')
        for r in table: tab.append(r)
        book.save(stage)

def write_text(text):
    if not stage or stage.suffix not in ('.txt','.py') or type(text) is not str:
        raise Limits('write_text() needs a text or Python output filename and a text value.')
    stage.write_text(text,encoding='utf-8')

def chart(labels,values,title=''):
    if not stage or stage.suffix!='.png':
        raise Limits('chart() needs a .png output filename.')
    if type(title) is not str or type(labels) not in (list,tuple) or type(values) not in (list,tuple) or not 0<len(labels)==len(values)<=150:
        raise Limits('chart() needs equally sized label and value lists (1 to 150 items).')
    from matplotlib.figure import Figure
    from matplotlib.backends.backend_agg import FigureCanvasAgg
    figure=Figure(figsize=(8,4.5),layout='constrained')
    FigureCanvasAgg(figure)
    ax=figure.subplots()
    ax.bar(range(len(labels)),[float(v) for v in values])
    ax.set_xticks(range(len(labels)),[str(x)[:50] for x in labels],rotation=30,ha='right')
    ax.set_title(title[:150])
    figure.savefig(stage,format='png',dpi=120)

# Every permitted value comes from literals, primitive containers, or the
# bounded helpers above. Only named pure operations and explicitly selected
# methods can be invoked. No general attribute inspection, imports or IO.
safe={n:getattr(builtins,n) for n in ('abs','all','any','bool','dict','enumerate','float','int','len',
    'list','max','min','print','range','reversed','round','set','sorted','str','sum','tuple','zip')}
def primitive_repr(value):
    # Validate nested data before formatting: callback/generator objects and
    # class metadata have no place in a public analysis result.
    if isinstance(value,Manifest):
        value=list(value)
    pending=[value]
    visited=set()
    while pending:
        part=pending.pop()
        if part is None or type(part) in (str,int,float,bool):
            continue
        if type(part) not in (dict,list,tuple,set):
            raise Limits("repr() accepts text, numbers and ordinary data containers.")
        if id(part) in visited:
            continue
        visited.add(id(part))
        if len(visited)>20000:
            raise Limits("repr() input is too large. Select a few sample rows.")
        if type(part) is dict:
            pending.extend(part.keys())
            pending.extend(part.values())
        else:
            pending.extend(part)
    fmt=reprlib.Repr()
    fmt.maxstring=2200
    fmt.maxlevel=8
    fmt.maxlist=fmt.maxtuple=fmt.maxdict=fmt.maxset=24
    return fmt.repr(value)
helpers={'repr':primitive_repr,'sheets':sheets,'rows':rows,'read_text':read_text,'read_json':read_json,'write_rows':write_rows,'write_text':write_text,'chart':chart}
methods={'get','keys','values','items','setdefault','append','extend','count','index','lower','upper',
    'strip','lstrip','rstrip','startswith','endswith','split','splitlines','join','replace','title','casefold','add'}
allowed=(ast.Module,ast.Expr,ast.Assign,ast.AugAssign,ast.Name,ast.Load,ast.Store,ast.Constant,ast.List,
    ast.Set,ast.Dict,ast.Tuple,ast.Call,ast.Attribute,ast.keyword,ast.Subscript,ast.Slice,ast.BinOp,
    ast.Add,ast.Sub,ast.Mult,ast.Div,ast.FloorDiv,ast.Mod,ast.Pow,ast.UnaryOp,ast.UAdd,ast.USub,ast.Not,
    ast.Compare,ast.Eq,ast.NotEq,ast.Lt,ast.LtE,ast.Gt,ast.GtE,ast.Is,ast.IsNot,ast.In,ast.NotIn,
    ast.BoolOp,ast.And,ast.Or,ast.If,ast.IfExp,ast.For,ast.Break,ast.Continue,ast.ListComp,ast.SetComp,
    ast.DictComp,ast.GeneratorExp,ast.comprehension,ast.Lambda,ast.arguments,ast.arg,
    ast.JoinedStr,ast.FormattedValue,ast.FunctionDef,ast.Return,ast.Pass)
def validate(tree):
    parents={part:node for node in ast.walk(tree) for part in ast.iter_child_nodes(node)}
    funcs=set(safe)|set(helpers)
    functions={node.name for node in tree.body if isinstance(node,ast.FunctionDef)}
    internal={}
    if len(parents)>2800:
        raise Limits('This analysis script exceeds 2,800 syntax nodes. Split it into smaller steps.')
    for node in ast.walk(tree):
        parent=parents.get(node)
        if not isinstance(node,allowed):
            if isinstance(node,(ast.Import,ast.ImportFrom)):
                name=node.module if isinstance(node,ast.ImportFrom) else ', '.join(a.name for a in node.names)
                raise Limits(f'Import {name!r} is unavailable. Use rows(), sheets(), read_text() or read_json() to inspect files.')
            raise Limits(f'Unsupported syntax {type(node).__name__!r} at line {getattr(node,"lineno",1)}. Use assignments, for loops and comprehensions.')
        if isinstance(node,ast.FunctionDef):
            if parent is not tree or node.name.startswith('_') or node.name in funcs or node.name=='files' or node.decorator_list or node.returns or getattr(node,'type_params',[]):
                raise Limits('Use ordinary top-level functions with plain names and no decorators or annotations.')
            node.name='__sydekyks_user_'+node.name
        if isinstance(node,(ast.Name,ast.arg)):
            name=node.id if isinstance(node,ast.Name) else node.arg
            if name.startswith('_') and name!='_' and not (name=='__name__' and isinstance(node,ast.Name) and isinstance(node.ctx,ast.Load)):
                raise Limits(f'Name {name!r} is private. Use a name such as data or result, or _ as a discard variable.')
            if name in functions and not (isinstance(parent,ast.Call) and parent.func is node):
                raise Limits('Use a declared function only as a direct call.')
            if name=='files' and (isinstance(node,ast.arg) or isinstance(node.ctx,ast.Store)):
                raise Limits("Name 'files' is the supplied input list. Store your own values in data or result.")
        if isinstance(node,ast.Attribute):
            if node.attr not in methods:
                raise Limits(f'Method or attribute {node.attr!r} is unavailable. Use ordinary lists, dictionaries, and the listed analysis helpers.')
            if not isinstance(parent,ast.Call) or parent.func is not node:
                raise Limits(f'Method {node.attr!r} must be called directly, e.g. data.{node.attr}(...).')
        if isinstance(node,ast.Call):
            if isinstance(node.func,ast.Name):
                if node.func.id not in funcs and node.func.id not in functions:
                    raise Limits(f'Function {node.func.id!r} is unavailable. Call the listed pure Python functions and analysis helpers directly.')
                internal[node.func]=node.func.id
            elif not isinstance(node.func,ast.Attribute):
                raise Limits(f'Indirect call {type(node.func).__name__!r} is unavailable. Call a listed function by name.')
            for kw in node.keywords:
                if kw.arg is None or kw.arg.startswith('_') or kw.arg=='file':
                    raise Limits(f'Call argument {kw.arg or "**kwargs"!r} is unavailable. Pass plain values and use an output helper for files.')
        if isinstance(node,ast.keyword) and node.arg=='key' and isinstance(node.value,ast.Name) and node.value.id in ('str','int','float','len','abs'):
            internal[node.value]=node.value.id
    # Only vetted call sites receive a private callable binding. A local
    # variable named rows or sum remains ordinary data. User source cannot
    # name an internal binding or call arbitrary variables and attributes.
    for node,name in internal.items():
        node.id=('__sydekyks_user_' if name in functions else '__sydekyks_call_')+name
def run_source(source, console):
    if len(source.encode('utf-8'))>18_000:
        raise Limits('The Python source exceeds the 18 KB script limit.')
    tree=ast.parse(source,mode='exec')
    validate(tree)
    calls={'__sydekyks_call_'+n:v for n,v in (safe|helpers).items()}
    env={'__builtins__':{},'__name__':'__main__',**calls,'files':Manifest(inputs)}
    with redirect_stdout(console):
        exec(compile(tree,'<analysis>','exec'),env,env)
def main():
    index=task.get('source_index')
    if index is None:
        source=task['code'].encode('utf-8')
    else:
        script=input_file(index)
        if script.suffix not in ('.py','.txt') or script.stat().st_size>18_000:
            raise Limits('Choose a Python or UTF-8 text script up to 18 KB.')
        source=script.read_bytes()
    console=Console()
    run_source(source.decode('utf-8-sig'),console)
    if stage and stage.suffix=='.py':
        if index is None and stage.exists():
            if stage.stat().st_size>18_000:
                raise Limits('The generated script exceeds the 18 KB source limit.')
            # A writer produced the script. Verify its actual bytes as a separate program.
            source=stage.read_bytes()
            console=Console()
            run_source(source.decode('utf-8-sig'),console)
        stage.write_bytes(source)
    if output:
        if not stage.is_file() or stage.stat().st_size>maxbytes:
            raise Limits('The script did not produce the requested output within the file limit.')
        (root/output).write_bytes(stage.read_bytes())
    return ''.join(console.parts).strip()
try:
    report={'ok':True,'text':main()}
except (Limits,KeyError,ValueError,TypeError,IndexError,SyntaxError,ZeroDivisionError,NameError) as error:
    report={'ok':False,'text':type(error).__name__+': '+str(error)[:250]}
except Exception as error:
    report={'ok':False,'text':'The remote analysis could not read or generate this file ('+type(error).__name__+').'}
report['read_files']=list(snapshots)
print(json.dumps(report,ensure_ascii=True))
"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verifies_app_free_policy() {
        let mut echoed = json!({"user_id":"test","toolkits":{"enabled":[]},"instant":false,
            "proxy_execute":{"enable":false},"workbench":{"enable":true,"sandbox_size":"standard",
            "proxy_execution_enabled":false,"tool_execution_enabled":false},
            "search":{"enable":true},"execute":{"enable_multi_execute":false},"manage_connections":{"enabled":false}});
        assert!(confirms_policy(&echoed, "test"));
        assert!(!confirms_policy(&echoed, "other"));
        echoed["workbench"]["tool_execution_enabled"] = true.into();
        assert!(!confirms_policy(&echoed, "test"));
    }
    #[test]
    fn signed_files_are_bound_to_approved_host_and_path() {
        let mut data = json!({"mount_relative_path":"abc.xlsx","sandbox_mount_prefix":"/mnt/files",
            "upload_url":"https://test.r2.cloudflarestorage.com/x?signature=example"});
        assert!(check_mount_url(&data, "abc.xlsx", "upload_url").is_ok());
        assert!(check_mount_url(&data, "other.xlsx", "upload_url").is_err());
        data["upload_url"] = "https://test.r2.cloudflarestorage.com.example/".into();
        assert!(check_mount_url(&data, "abc.xlsx", "upload_url").is_err());
        assert!(!flat_path("../file.xlsx"));
        assert!(!flat_path("a/file.xlsx"));
        assert!(!flat_path(".hidden"));
    }
    #[test]
    fn verifies_python_output_and_preserves_confirmed_failures() {
        let mut data = json!({"result_type":"completed","log_id":"log_qa","data":{"stdout":"{\"ok\":true,\"text\":\"4\"}\n","error":null}});
        let result = python_receipt(&data).unwrap();
        assert!(result.success && result.sandbox_executed && result.text == "4");
        data["data"]["stdout"] = "missing receipt".into();
        assert!(python_receipt(&data).is_err());
        data["result_type"] = "failed".into();
        assert!(!python_receipt(&data).unwrap().success);
    }
    #[test]
    fn only_confirmed_supplier_sandbox_capacity_is_typed() {
        let message =
            "Concurrent sandbox limit exceeded for this organization. Limit: 5 active sandboxes.";
        let mut reply = json!({"result_type":"failed","error":message});
        let result = python_receipt(&reply).unwrap();
        assert!(result.capacity_limited && !result.success && !result.sandbox_executed);
        assert!(!result.text.contains("this organization"));
        reply["error"] = "Other upstream error with sensitive details".into();
        let other = python_receipt(&reply).unwrap();
        assert!(!other.capacity_limited && !other.text.contains("sensitive"));
        let completed = json!({"result_type":"completed","data":{"stdout":json!({"ok":false,"text":message}).to_string()}});
        let script_error = python_receipt(&completed).unwrap();
        assert!(
            script_error.sandbox_executed
                && !script_error.success
                && !script_error.capacity_limited
        );
    }
}
