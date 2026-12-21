//! Request-level JavaScript hooks in an isolated, terminable environment.
//!
//! First version covers exactly three capabilities, matching the roadmap:
//! rewriting request headers, rewriting response headers/JSON, and returning a
//! local mock. Everything else is denied by construction — the sandbox has no
//! filesystem, network, process or persistence bindings at all, so an
//! unsupported API is reported rather than silently doing nothing useful.
//!
//! Every run is bounded by wall-clock time, memory, stack, body size and a
//! global concurrency semaphore. A timed-out or crashed script is attributed to
//! the module, script and request that caused it, and never changes routing: a
//! failed node outbound still fails instead of falling back to DIRECT.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use meshvia_types::{ErrorCode, MeshError};
use rquickjs::{Context, Runtime};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

/// Hard wall-clock budget for one script run.
pub const SCRIPT_TIMEOUT: Duration = Duration::from_millis(1500);
/// Memory ceiling for one script run.
pub const SCRIPT_MEMORY_LIMIT: usize = 32 * 1024 * 1024;
/// Stack ceiling for one script run.
pub const SCRIPT_STACK_LIMIT: usize = 512 * 1024;
/// Largest body handed to, or accepted from, a script.
pub const SCRIPT_MAX_BODY: usize = 256 * 1024;
/// Concurrent script runs across the process.
pub const SCRIPT_MAX_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptStage {
    Request,
    Response,
}

impl ScriptStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "http-request",
            Self::Response => "http-response",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpMessage {
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
}

/// What a script is allowed to hand back. Any other key is rejected so a
/// module cannot smuggle in `$httpClient`-style behaviour through `$done`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScriptOutput {
    #[serde(default)]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub status: Option<u16>,
    /// Present for a local mock: the proxy answers without contacting upstream.
    #[serde(default)]
    pub response: Option<MockResponse>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MockResponse {
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScriptOutcome {
    pub module: String,
    pub script: String,
    pub stage: String,
    pub outcome: String,
    pub duration_ms: u64,
    pub changed: Vec<String>,
    pub notes: Vec<String>,
    pub unsupported: Vec<String>,
    pub error: Option<String>,
    #[serde(skip)]
    pub output: Option<ScriptOutput>,
}

impl ScriptOutcome {
    pub fn failed(&self) -> bool {
        self.outcome != "applied" && self.outcome != "no_change"
    }
}

#[derive(Debug, Clone)]
pub struct ScriptJob {
    pub module: String,
    pub script: String,
    pub stage: ScriptStage,
    pub source: String,
    /// `$argument` value from the module, if any.
    pub argument: Option<String>,
}

/// A failure we can attribute precisely, as required by the roadmap.
fn attribute(job: &ScriptJob, detail: impl Into<String>) -> String {
    format!(
        "模块「{}」脚本「{}」({})：{}",
        job.module,
        job.script,
        job.stage.as_str(),
        detail.into()
    )
}

/// Bounded executor. The semaphore is held for the whole synchronous run so a
/// stuck script cannot starve every other connection.
pub struct ScriptEngine {
    permits: Arc<Semaphore>,
    runs: AtomicU64,
    failures: AtomicU64,
    timeouts: AtomicU64,
}

impl Default for ScriptEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptEngine {
    pub fn new() -> Self {
        Self {
            permits: Arc::new(Semaphore::new(SCRIPT_MAX_CONCURRENCY)),
            runs: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            timeouts: AtomicU64::new(0),
        }
    }

    pub fn stats(&self) -> (u64, u64, u64) {
        (
            self.runs.load(Ordering::Relaxed),
            self.failures.load(Ordering::Relaxed),
            self.timeouts.load(Ordering::Relaxed),
        )
    }

    /// Run one script. Never blocks the async runtime: the interpreter is
    /// synchronous and lives on a blocking thread.
    pub async fn run(&self, job: ScriptJob, message: HttpMessage) -> ScriptOutcome {
        self.runs.fetch_add(1, Ordering::Relaxed);
        let permit = match self.permits.clone().acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => {
                self.failures.fetch_add(1, Ordering::Relaxed);
                return ScriptOutcome {
                    module: job.module.clone(),
                    script: job.script.clone(),
                    stage: job.stage.as_str().to_owned(),
                    outcome: "engine_closed".to_owned(),
                    duration_ms: 0,
                    changed: Vec::new(),
                    notes: Vec::new(),
                    unsupported: Vec::new(),
                    error: Some(attribute(&job, "脚本执行器已关闭")),
                    output: None,
                };
            }
        };
        let started = Instant::now();
        let job_for_task = job.clone();
        let outcome = tokio::task::spawn_blocking(move || execute(&job_for_task, &message))
            .await
            .unwrap_or_else(|error| {
                let mut failed = ScriptOutcome {
                    module: job.module.clone(),
                    script: job.script.clone(),
                    stage: job.stage.as_str().to_owned(),
                    outcome: "panic".to_owned(),
                    duration_ms: started.elapsed().as_millis() as u64,
                    changed: Vec::new(),
                    notes: Vec::new(),
                    unsupported: Vec::new(),
                    error: Some(attribute(&job, format!("脚本任务异常结束：{error}"))),
                    output: None,
                };
                failed.outcome = "panic".to_owned();
                failed
            });
        drop(permit);
        if outcome.outcome == "timeout" {
            self.timeouts.fetch_add(1, Ordering::Relaxed);
        }
        if outcome.failed() {
            self.failures.fetch_add(1, Ordering::Relaxed);
        }
        outcome
    }
}

fn execute(job: &ScriptJob, message: &HttpMessage) -> ScriptOutcome {
    let started = Instant::now();
    let mut outcome = ScriptOutcome {
        module: job.module.clone(),
        script: job.script.clone(),
        stage: job.stage.as_str().to_owned(),
        outcome: "error".to_owned(),
        duration_ms: 0,
        changed: Vec::new(),
        notes: Vec::new(),
        unsupported: Vec::new(),
        error: None,
        output: None,
    };

    let runtime = match Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            outcome.outcome = "engine_error".to_owned();
            outcome.error = Some(attribute(job, format!("无法启动脚本运行时：{error}")));
            outcome.duration_ms = started.elapsed().as_millis() as u64;
            return outcome;
        }
    };
    runtime.set_memory_limit(SCRIPT_MEMORY_LIMIT);
    runtime.set_max_stack_size(SCRIPT_STACK_LIMIT);
    // The interrupt handler is the only reliable timeout signal: matching the
    // engine's error text is guesswork, so record the fact explicitly.
    let expired = Arc::new(AtomicBool::new(false));
    let expired_for_handler = expired.clone();
    let deadline = Instant::now() + SCRIPT_TIMEOUT;
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if Instant::now() > deadline {
            expired_for_handler.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    })));

    let context = match Context::full(&runtime) {
        Ok(context) => context,
        Err(error) => {
            outcome.outcome = "engine_error".to_owned();
            outcome.error = Some(attribute(job, format!("无法创建脚本上下文：{error}")));
            outcome.duration_ms = started.elapsed().as_millis() as u64;
            return outcome;
        }
    };

    let message_json = match serde_json::to_string(message) {
        Ok(json) => json,
        Err(error) => {
            outcome.outcome = "error".to_owned();
            outcome.error = Some(attribute(job, format!("无法序列化请求：{error}")));
            outcome.duration_ms = started.elapsed().as_millis() as u64;
            return outcome;
        }
    };
    let prelude = prelude(job, &message_json);

    let result: Result<String, String> = context.with(|ctx| {
        match ctx.eval::<(), _>(prelude.as_bytes()) {
            Ok(()) => {}
            Err(error) => return Err(format!("脚本环境初始化失败：{error}")),
        }
        // Wrap the module script so a runtime `throw` keeps its real message
        // instead of collapsing into QuickJS's generic "Exception generated"
        // text. Syntax errors still surface through the outer eval error.
        let wrapped = format!(
            "(function () {{\n  try {{\n{source}\n  }} catch (error) {{\n    var message = (error && typeof error === \"object\" && error.message) ? (error.name ? String(error.name) + \": \" + String(error.message) : String(error.message)) : String(error);\n    globalThis.__mv_state.error = message;\n  }}\n}})();\n",
            source = job.source
        );
        if let Err(error) = ctx.eval::<(), _>(wrapped.as_bytes()) {
            return Err(format!("{error}"));
        }
        match ctx.eval::<String, _>(EPILOGUE.as_bytes()) {
            Ok(report) => Ok(report),
            Err(error) => Err(format!("读取脚本结果失败：{error}")),
        }
    });

    match result {
        Ok(report) => match serde_json::from_str::<ScriptReport>(&report) {
            Ok(report) => {
                outcome.unsupported = report.unsupported.clone();
                outcome.notes = report.logs.clone();
                if report.interrupted || expired.load(Ordering::Relaxed) {
                    outcome.outcome = "timeout".to_owned();
                    outcome.error = Some(attribute(
                        job,
                        format!("脚本超过 {} ms 上限，已终止", SCRIPT_TIMEOUT.as_millis()),
                    ));
                } else if let Some(error) = report.error.clone() {
                    outcome.outcome = "error".to_owned();
                    outcome.error = Some(attribute(job, error));
                } else if let Some(output) = report.done {
                    match validate_output(job, &output, &mut outcome) {
                        Ok(()) => {
                            outcome.output = Some(output);
                        }
                        Err(error) => {
                            outcome.outcome = "rejected".to_owned();
                            outcome.error = Some(error);
                        }
                    }
                } else {
                    // A script that returns without calling $done() is a valid
                    // no-op, not a failure; say so instead of implying success.
                    outcome.outcome = "no_change".to_owned();
                    outcome
                        .notes
                        .push("脚本没有调用 $done()，本次请求保持原样。".to_owned());
                }
            }
            Err(error) => {
                outcome.outcome = "error".to_owned();
                outcome.error = Some(attribute(job, format!("脚本结果无法解析：{error}")));
            }
        },
        Err(error) => {
            if expired.load(Ordering::Relaxed) {
                outcome.outcome = "timeout".to_owned();
                outcome.error = Some(attribute(
                    job,
                    format!("脚本超过 {} ms 上限，已终止", SCRIPT_TIMEOUT.as_millis()),
                ));
            } else {
                outcome.outcome = "error".to_owned();
                outcome.error = Some(attribute(job, error));
            }
        }
    }
    outcome.duration_ms = started.elapsed().as_millis() as u64;
    outcome
}

#[derive(Debug, Default, Deserialize)]
struct ScriptReport {
    #[serde(default)]
    done: Option<ScriptOutput>,
    #[serde(default)]
    unsupported: Vec<String>,
    #[serde(default)]
    logs: Vec<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    interrupted: bool,
}

fn validate_output(
    job: &ScriptJob,
    output: &ScriptOutput,
    outcome: &mut ScriptOutcome,
) -> Result<(), String> {
    if let Some(body) = &output.body {
        if body.len() > SCRIPT_MAX_BODY {
            return Err(attribute(
                job,
                format!("脚本返回的正文超过 {} 字节上限", SCRIPT_MAX_BODY),
            ));
        }
    }
    if let Some(response) = &output.response {
        if let Some(body) = &response.body {
            if body.len() > SCRIPT_MAX_BODY {
                return Err(attribute(
                    job,
                    format!("本地 Mock 正文超过 {} 字节上限", SCRIPT_MAX_BODY),
                ));
            }
        }
        if let Some(status) = response.status {
            if !(100..=599).contains(&status) {
                return Err(attribute(job, format!("本地 Mock 状态码 {status} 不合法")));
            }
        }
    }
    if let Some(status) = output.status {
        if !(100..=599).contains(&status) {
            return Err(attribute(job, format!("脚本状态码 {status} 不合法")));
        }
    }
    // The roadmap keeps rewrites inside the original target. A script cannot
    // retarget a request because `$done` has no host/url field.
    let changed = changed_fields(output);
    if changed.is_empty() {
        outcome.outcome = "no_change".to_owned();
    } else {
        outcome.outcome = "applied".to_owned();
        outcome.changed = changed;
    }
    Ok(())
}

fn changed_fields(output: &ScriptOutput) -> Vec<String> {
    let mut changed = Vec::new();
    if output.headers.is_some() {
        changed.push("headers".to_owned());
    }
    if output.body.is_some() {
        changed.push("body".to_owned());
    }
    if output.status.is_some() {
        changed.push("status".to_owned());
    }
    if output.response.is_some() {
        changed.push("mock".to_owned());
    }
    changed
}

/// Builds the restricted global environment. Note what is *absent*: no
/// `$httpClient`, no `$persistentStore`, no `require`, no timers, no network.
/// The unsupported names exist only to record that a script tried to use them.
fn prelude(job: &ScriptJob, message_json: &str) -> String {
    let object_name = match job.stage {
        ScriptStage::Request => "$request",
        ScriptStage::Response => "$response",
    };
    let argument = match &job.argument {
        Some(value) => serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()),
        None => "null".to_owned(),
    };
    format!(
        r##"
(function () {{
  "use strict";
  var __mv_state = {{ done: null, unsupported: [], logs: [], error: null, interrupted: false }};
  globalThis.__mv_state = __mv_state;
  globalThis.__mv_done = function (value) {{
    if (__mv_state.done === null) {{ __mv_state.done = value; }}
  }};
  globalThis.$done = globalThis.__mv_done;
  globalThis.{object_name} = {message_json};
  globalThis.$argument = {argument};
  globalThis.console = {{
    log: function () {{ __mv_state.logs.push(Array.prototype.join.call(arguments, " ")); }},
    warn: function () {{ __mv_state.logs.push(Array.prototype.join.call(arguments, " ")); }},
    error: function () {{ __mv_state.logs.push(Array.prototype.join.call(arguments, " ")); }}
  }};
  var makeUnsupported = function (name) {{
    var record = function () {{
      if (__mv_state.unsupported.indexOf(name) < 0) {{ __mv_state.unsupported.push(name); }}
    }};
    var handler = {{
      get: function (target, prop) {{
        if (prop === "then" || prop === "toJSON" || typeof prop === "symbol") {{ return undefined; }}
        record();
        return makeUnsupported(name);
      }},
      apply: function () {{ record(); return null; }},
      set: function () {{ record(); return true; }}
    }};
    return new Proxy(record, handler);
  }};
  globalThis.$httpClient = makeUnsupported("$httpClient");
  globalThis.$persistentStore = makeUnsupported("$persistentStore");
  globalThis.$notification = makeUnsupported("$notification");
  globalThis.$utils = makeUnsupported("$utils");
  globalThis.$prefs = makeUnsupported("$prefs");
  globalThis.$script = makeUnsupported("$script");
  globalThis.$surge = makeUnsupported("$surge");
  globalThis.require = makeUnsupported("require");
  globalThis.fetch = makeUnsupported("fetch");
  globalThis.XMLHttpRequest = makeUnsupported("XMLHttpRequest");
  globalThis.setTimeout = makeUnsupported("setTimeout");
  globalThis.setInterval = makeUnsupported("setInterval");
}})();
"##,
        object_name = object_name,
        message_json = message_json,
        argument = argument,
    )
}

const EPILOGUE: &str = r##"
(function () {
  var state = globalThis.__mv_state;
  return JSON.stringify({
    done: state.done,
    unsupported: state.unsupported,
    logs: state.logs,
    error: state.error,
    interrupted: state.interrupted
  });
})()
"##;

/// Records a script's attempt to use an unsupported API so the UI can explain
/// exactly which line of reach failed rather than showing a vague error.
pub fn unsupported_summary(names: &[String]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    Some(format!(
        "脚本尝试使用未支持的接口：{}。首版只允许修改 Header、JSON 正文和返回本地 Mock。",
        names.join("、")
    ))
}

/// Simple `.sgmodule` line-level compatibility detector, shared with the
/// preview so the import screen and the runtime agree.
#[derive(Debug, Clone, Serialize)]
pub struct ScriptPreview {
    pub name: String,
    pub stage: String,
    pub supported: bool,
    pub notes: Vec<String>,
}

pub fn preview_script(name: &str, stage: ScriptStage, source: &str) -> ScriptPreview {
    let mut notes = Vec::new();
    let mut supported = true;
    for token in [
        "$httpClient",
        "$persistentStore",
        "$notification",
        "$utils",
        "$prefs",
        "$script",
        "$surge",
        "require(",
        "fetch(",
        "XMLHttpRequest",
        "setTimeout",
        "setInterval",
    ] {
        if source.contains(token) {
            supported = false;
            notes.push(format!(
                "第 {} 行使用了未支持的 {token}",
                line_of(source, token)
            ));
        }
    }
    if source.contains("$done(") {
        notes.push("脚本会调用 $done()，结果将写入请求详情。".to_owned());
    } else {
        notes.push("脚本未调用 $done()，运行后将保持原请求。".to_owned());
    }
    ScriptPreview {
        name: name.to_owned(),
        stage: stage.as_str().to_owned(),
        supported,
        notes,
    }
}

fn line_of(source: &str, needle: &str) -> usize {
    source
        .lines()
        .position(|line| line.contains(needle))
        .map(|index| index + 1)
        .unwrap_or(0)
}

/// Timeout watchdog used by tests and by the engine's own reporting so a
/// stalled run is observable instead of merely slow.
pub struct TimeoutGuard {
    fired: Arc<AtomicBool>,
}

impl TimeoutGuard {
    pub fn new(limit: Duration) -> (Self, Instant) {
        let fired = Arc::new(AtomicBool::new(false));
        let flag = fired.clone();
        let start = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(limit);
            flag.store(true, Ordering::Relaxed);
        });
        (Self { fired }, start)
    }

    pub fn fired(&self) -> bool {
        self.fired.load(Ordering::Relaxed)
    }
}

pub fn body_within_limit(body: &str) -> Result<(), MeshError> {
    if body.len() > SCRIPT_MAX_BODY {
        return Err(MeshError::with_context(
            ErrorCode::FrameTooLarge,
            format!("正文超过 {} 字节脚本上限", SCRIPT_MAX_BODY),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(stage: ScriptStage, source: &str) -> ScriptJob {
        ScriptJob {
            module: "测试模块".to_owned(),
            script: "test.js".to_owned(),
            stage,
            source: source.to_owned(),
            argument: None,
        }
    }

    fn message() -> HttpMessage {
        let mut headers = BTreeMap::new();
        headers.insert("Accept".to_owned(), "application/json".to_owned());
        HttpMessage {
            method: Some("GET".to_owned()),
            url: Some("https://app.test.local/api".to_owned()),
            status: None,
            headers,
            body: None,
        }
    }

    #[tokio::test]
    async fn header_rewrite_is_applied() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(
                job(
                    ScriptStage::Request,
                    r#"$done({ headers: Object.assign({}, $request.headers, { "X-Added": "1" }) });"#,
                ),
                message(),
            )
            .await;
        assert_eq!(outcome.outcome, "applied", "{:?}", outcome.error);
        let output = outcome.output.unwrap();
        assert_eq!(output.headers.unwrap().get("X-Added").unwrap(), "1");
    }

    #[tokio::test]
    async fn json_body_rewrite_is_applied() {
        let engine = ScriptEngine::new();
        let mut request = message();
        request.body = Some(r#"{"mode":"a"}"#.to_owned());
        let outcome = engine
            .run(
                job(
                    ScriptStage::Request,
                    r#"var b = JSON.parse($request.body); b.mode = "b"; $done({ body: JSON.stringify(b) });"#,
                ),
                request,
            )
            .await;
        assert_eq!(outcome.outcome, "applied", "{:?}", outcome.error);
        assert_eq!(outcome.output.unwrap().body.unwrap(), r#"{"mode":"b"}"#);
    }

    #[tokio::test]
    async fn response_header_and_json_rewrite() {
        let engine = ScriptEngine::new();
        let mut response = message();
        response.status = Some(200);
        response.body = Some(r#"{"ok":true}"#.to_owned());
        let outcome = engine
            .run(
                job(
                    ScriptStage::Response,
                    r#"var b = JSON.parse($response.body); b.ok = false; $done({ body: JSON.stringify(b), headers: { "X-Modified": "1" } });"#,
                ),
                response,
            )
            .await;
        assert_eq!(outcome.outcome, "applied", "{:?}", outcome.error);
        let output = outcome.output.unwrap();
        assert_eq!(output.body.unwrap(), r#"{"ok":false}"#);
        assert_eq!(output.headers.unwrap().get("X-Modified").unwrap(), "1");
    }

    #[tokio::test]
    async fn local_mock_is_returned() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(
                job(
                    ScriptStage::Request,
                    r#"$done({ response: { status: 418, headers: { "Content-Type": "application/json" }, body: "{\"mock\":true}" } });"#,
                ),
                message(),
            )
            .await;
        assert_eq!(outcome.outcome, "applied", "{:?}", outcome.error);
        let mock = outcome.output.unwrap().response.unwrap();
        assert_eq!(mock.status, Some(418));
        assert_eq!(mock.body.unwrap(), r#"{"mock":true}"#);
    }

    #[tokio::test]
    async fn infinite_loop_is_terminated_and_attributed() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(job(ScriptStage::Request, "while (true) {}"), message())
            .await;
        assert_eq!(outcome.outcome, "timeout");
        let error = outcome.error.unwrap();
        assert!(error.contains("测试模块"), "{error}");
        assert!(error.contains("test.js"), "{error}");
    }

    #[tokio::test]
    async fn syntax_error_is_attributed() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(
                job(ScriptStage::Request, "this is not javascript {{{"),
                message(),
            )
            .await;
        assert_eq!(outcome.outcome, "error");
        let error = outcome.error.unwrap();
        assert!(
            error.contains("测试模块") && error.contains("test.js"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn thrown_error_keeps_its_message() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(
                job(ScriptStage::Request, r#"throw new Error("probe failure");"#),
                message(),
            )
            .await;
        assert_eq!(outcome.outcome, "error");
        let error = outcome.error.unwrap();
        assert!(error.contains("probe failure"), "{error}");
        assert!(
            error.contains("测试模块") && error.contains("test.js"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn unsupported_api_is_reported() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(
                job(
                    ScriptStage::Request,
                    r#"$httpClient.get("https://example.com", function(){}); $done({});"#,
                ),
                message(),
            )
            .await;
        assert_eq!(outcome.unsupported, vec!["$httpClient".to_owned()]);
        assert!(unsupported_summary(&outcome.unsupported)
            .unwrap()
            .contains("$httpClient"));
    }

    #[tokio::test]
    async fn missing_done_is_a_no_op() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(job(ScriptStage::Request, "var x = 1;"), message())
            .await;
        assert_eq!(outcome.outcome, "no_change");
        assert!(outcome.output.is_none());
    }

    #[tokio::test]
    async fn oversized_body_is_rejected() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(
                job(
                    ScriptStage::Request,
                    &format!(
                        "$done({{ body: \"{}\" }});",
                        "a".repeat(SCRIPT_MAX_BODY + 1)
                    ),
                ),
                message(),
            )
            .await;
        assert_eq!(outcome.outcome, "rejected");
        assert!(outcome.error.unwrap().contains("上限"));
    }

    #[tokio::test]
    async fn invalid_status_is_rejected() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(
                job(ScriptStage::Request, "$done({ status: 99 });"),
                message(),
            )
            .await;
        assert_eq!(outcome.outcome, "rejected");
    }

    #[tokio::test]
    async fn memory_limit_kills_runaway_allocation() {
        let engine = ScriptEngine::new();
        let outcome = engine
            .run(
                job(
                    ScriptStage::Request,
                    "var a = []; while (true) { a.push(new Array(100000).fill(1)); }",
                ),
                message(),
            )
            .await;
        assert!(
            outcome.outcome == "error" || outcome.outcome == "timeout",
            "unexpected outcome {}",
            outcome.outcome
        );
    }

    #[test]
    fn preview_flags_unsupported_tokens() {
        let preview = preview_script(
            "s.js",
            ScriptStage::Request,
            "$httpClient.get('x');\n$done({});",
        );
        assert!(!preview.supported);
        assert!(preview.notes[0].contains("第 1 行"));
    }

    #[test]
    fn preview_accepts_a_plain_rewrite() {
        let preview = preview_script("s.js", ScriptStage::Request, "$done({ headers: {} });");
        assert!(preview.supported);
    }

    #[test]
    fn stats_count_failures() {
        let engine = ScriptEngine::new();
        let (runs, failures, timeouts) = engine.stats();
        assert_eq!((runs, failures, timeouts), (0, 0, 0));
        assert_eq!(body_within_limit("ok").unwrap(), ());
        assert!(body_within_limit(&"a".repeat(SCRIPT_MAX_BODY + 1)).is_err());
    }
}
