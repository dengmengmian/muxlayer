#!/usr/bin/env node
// Captures UI state screenshots (normal / loading / error / empty / executing)
// from the production frontend with mocked Tauri IPC. This is UI fixture
// evidence only; it is not a substitute for real-operation acceptance.
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { spawn } from "node:child_process";
import { chromium } from "playwright";

const root = process.cwd();
const outDir = path.join(
  root,
  "docs/evidence/final-closure-20261215/screenshots"
);
fs.mkdirSync(outDir, { recursive: true });

if (!fs.existsSync(path.join(root, "dist/index.html"))) {
  throw new Error("dist/index.html missing; run pnpm build first");
}

const smokeSource = fs.readFileSync(
  path.join(root, "scripts/test-playwright-smoke.mjs"),
  "utf8"
);
const start = smokeSource.indexOf("function tauriMockScript()");
const end = smokeSource.indexOf("\nasync function launchBrowser()");
if (start < 0 || end < 0) throw new Error("cannot extract tauri mock");
const tauriMockScript = new Function(
  `${smokeSource.slice(start, end)}; return tauriMockScript();`
)();

const host = "127.0.0.1";
const port = Number(process.env.MUXLAYER_UI_STATES_PORT || (await freePort()));
const baseUrl = `http://${host}:${port}`;
const server = spawn(
  process.execPath,
  [
    path.join(root, "node_modules/vite/bin/vite.js"),
    "preview",
    "--host",
    host,
    "--port",
    String(port),
  ],
  {
    cwd: root,
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, BROWSER: "none" },
  }
);
let stdout = "";
let stderr = "";
server.stdout.on("data", (c) => (stdout += c.toString()));
server.stderr.on("data", (c) => (stderr += c.toString()));

const provider = {
  id: "p1",
  name: "DeepSeek Golden",
  provider_type: "deepseek",
  base_url: "https://api.deepseek.com",
  api_key: null,
  masked_api_key: "sk-***",
  default_model: "deepseek-flash",
  reasoning_model: null,
  supported_models: JSON.stringify(["deepseek-flash"]),
  model_capabilities: JSON.stringify({
    "deepseek-flash": ["text", "tools", "vision"],
  }),
  model_context_windows: JSON.stringify({ "deepseek-flash": 1000000 }),
  model_mapping: null,
  extra_headers: null,
  anthropic_base_url: null,
  responses_base_url: "https://api.deepseek.com",
  auto_cache_control: true,
  protocol: JSON.stringify(["openai_chat_completions", "openai_responses"]),
  timeout_seconds: 120,
  enabled: true,
  is_active: true,
  status: "connected",
  availability: "verified",
  requires_api_key: true,
  last_verify_error_code: null,
  last_verified_at: "2026-12-15T00:00:00Z",
  supports_vision: true,
  supports_cache: null,
  created_at: "2026-12-15T00:00:00Z",
  updated_at: "2026-12-15T00:00:00Z",
};

const scan = {
  status: "completed",
  previous_status: null,
  started_at: "2026-12-15T00:00:00Z",
  finished_at: "2026-12-15T00:00:01Z",
  sessions_seen: 1,
  source_errors: [],
  agents: [],
};
const capabilities = {
  discover: true,
  read_history: true,
  native_resume_supported: true,
  muxlayer_resume: true,
  muxlayer_attach: true,
  muxlayer_submit: true,
  muxlayer_steer: true,
  muxlayer_interrupt: true,
  muxlayer_approval: true,
  muxlayer_clarification: true,
};
const sessionItem = {
  device_id: "local",
  agent: "codeleveler",
  native_session_id: "session-running-1",
  namespace: "ns",
  title: "Inspect gateway release",
  title_source: "goal",
  project: "/workspace/demo",
  cwd: "/workspace/demo",
  created_at: "2026-12-15T00:00:00Z",
  updated_at: "2026-12-15T00:01:00Z",
  last_message_summary: "Running release checks",
  read_status: "readable",
  source_availability: "available",
  last_error: null,
  native_history_status: "completed",
  native_status_source: "event_msg",
  runtime_status: "running",
  runtime_verified: true,
  conflict: false,
  source_path: "/tmp/session-running-1.jsonl",
  message_count: 2,
  bad_line_count: 0,
  attention: [],
  resume_command: null,
  capabilities,
};
const liveView = {
  agent: "codeleveler",
  native_session_id: "session-running-1",
  namespace: "ns",
  project: "/workspace/demo",
  socket: "/tmp/leveler-run.sock",
  generation: 1,
  reconnect_attempt: 0,
  reconnect_limit: 8,
  connection_error: "",
  accepting_work: true,
  runtime_capabilities: [],
  capabilities,
  unresolved_operations: [],
  connection: "synced",
  runtime_online: true,
  runtime_id: "runtime-demo",
  runtime_pid: 12345,
  turn_running: true,
  native_status: "running",
  task_terminal: "",
  goal: "Inspect gateway release",
  plan_steps: [
    { description: "Run release checks", status: "in_progress" },
    { description: "Summarize findings", status: "pending" },
  ],
  messages: [
    {
      key: "m1",
      role: "user",
      kind: "text",
      text: "Inspect gateway release",
      tool_name: "",
      tool_detail: "",
      streaming: false,
    },
    {
      key: "m2",
      role: "assistant",
      kind: "text",
      text: "Running release checks now...",
      tool_name: "",
      tool_detail: "",
      streaming: true,
    },
  ],
  approval: null,
  clarification: null,
  background: [],
  omitted_turns: 0,
  missed_deltas: false,
  restarted: false,
  resumable_task: false,
  last_sequence: 42,
  has_sequence: true,
};

function overrideScript(mode) {
  return `
    (() => {
      const base = window.__TAURI_INTERNALS__;
      const providers = ${JSON.stringify([provider])};
      const sessionItem = ${JSON.stringify(sessionItem)};
      const liveView = ${JSON.stringify(liveView)};
      const scan = ${JSON.stringify(scan)};
      const mode = ${JSON.stringify(mode)};
      window.__TAURI_INTERNALS__ = {
        ...base,
        invoke(cmd, args) {
          if (cmd === "list_providers") {
            if (mode === "loading") return new Promise(() => {});
            if (mode === "error") return Promise.reject({ code: "PROVIDER_LOAD_FAILED", message: "Provider database unavailable" });
            if (mode === "empty") return Promise.resolve([]);
            return Promise.resolve(providers);
          }
          if (cmd === "list_provider_runtime_status") return Promise.resolve([]);
          if (cmd === "session_refresh" || cmd === "session_scan_status") return Promise.resolve(scan);
          if (cmd === "session_projects") return Promise.resolve(["/workspace/demo"]);
          if (cmd === "session_leveler_probe") return Promise.resolve([]);
          if (cmd === "session_list") {
            return Promise.resolve({
              device_id: "local",
              items: [sessionItem],
              sort: "updated_at_desc",
              attention: [],
              attention_total: 0,
              next_cursor: null,
              scan,
              source_errors: [],
            });
          }
          if (cmd === "session_leveler_operations") return Promise.resolve([]);
          if (cmd === "session_leveler_view") return Promise.resolve(liveView);
          if (cmd === "session_read") {
            return Promise.resolve({
              device_id: "local",
              agent: "codeleveler",
              native_session_id: "session-running-1",
              namespace: "ns",
              messages: [
                { id: "h1", role: "user", kind: "text", text: "Inspect gateway release", text_truncated: false, tool_name: null, tool_detail: null, tool_detail_truncated: false, created_at: "2026-12-15T00:00:00Z", auxiliary: false },
              ],
              older_cursor: null,
              read_status: "readable",
              source_availability: "available",
              error: null,
              native_history_status: "completed",
              native_status_source: "event_msg",
              runtime_status: "running",
              runtime_verified: true,
            });
          }
          return base.invoke(cmd, args);
        },
      };
    })();
  `;
}

let browser;
let failed = false;
const results = [];
try {
  await waitForHttp(baseUrl);
  browser = await launchBrowser();
  for (const state of [
    {
      name: "normal",
      mode: "normal",
      path: "/providers",
      waitText: "DeepSeek Golden",
    },
    {
      name: "loading",
      mode: "loading",
      path: "/providers",
      waitText: /Loading|加载/,
    },
    {
      name: "error",
      mode: "error",
      path: "/providers",
      waitText: "Provider database unavailable",
    },
    {
      name: "empty",
      mode: "empty",
      path: "/providers",
      waitText: "No providers",
    },
    {
      name: "executing",
      mode: "executing",
      path: "/sessions",
      waitText: "Inspect gateway release",
      select: true,
    },
  ]) {
    const context = await browser.newContext({
      viewport: { width: 1280, height: 800 },
    });
    await context.addInitScript({
      content: `try { localStorage.setItem("agentgate_locale", "en"); } catch {}`,
    });
    await context.addInitScript({
      content: tauriMockScript + overrideScript(state.mode),
    });
    const page = await context.newPage();
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    await page.goto(baseUrl + state.path, { waitUntil: "networkidle" });
    await page.locator("main").waitFor({ state: "visible", timeout: 10000 });
    const waiter =
      state.mode === "loading"
        ? page.getByRole("status", { name: state.waitText }).first()
        : page.getByText(state.waitText).first();
    await waiter.waitFor({ state: "visible", timeout: 10000 });
    if (state.select) {
      await page
        .getByRole("button", { name: /Inspect gateway release/ })
        .first()
        .click();
      await page
        .getByText("Running release checks now...")
        .first()
        .waitFor({ state: "visible", timeout: 10000 });
      await page.waitForTimeout(400);
    } else {
      await page.waitForTimeout(300);
    }
    if (
      await page
        .locator("main")
        .getByText(/\.undefined|failed to render/i)
        .count()
    ) {
      throw new Error("UI fixture contract mismatch: " + state.name);
    }
    const file = path.join(outDir, `ui-${state.name}.png`);
    await page.screenshot({ path: file, fullPage: false });
    results.push({
      state: state.name,
      path: state.path,
      file: path.relative(root, file),
      pageErrors: errors,
    });
    await context.close();
  }
  if (results.some((r) => r.pageErrors.length > 0)) failed = true;
  console.log(JSON.stringify({ results, failed }, null, 2));
} catch (error) {
  failed = true;
  console.error(
    error instanceof Error ? error.stack || error.message : String(error)
  );
  console.error("preview stdout:", stdout.slice(-1000));
  console.error("preview stderr:", stderr.slice(-1000));
} finally {
  try {
    await browser?.close();
  } catch {}
  server.kill("SIGTERM");
  await new Promise((resolve) => {
    const timer = setTimeout(resolve, 1500);
    server.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
  });
  process.exit(failed ? 1 : 0);
}

async function freePort() {
  return await new Promise((resolve, reject) => {
    const srv = http.createServer();
    srv.on("error", reject);
    srv.listen(0, host, () => {
      const address = srv.address();
      srv.close(() => resolve(address.port));
    });
  });
}

async function waitForHttp(url) {
  const deadline = Date.now() + 30000;
  while (Date.now() < deadline) {
    const ok = await new Promise((resolve) => {
      const req = http.get(url, (res) => {
        res.resume();
        resolve(res.statusCode && res.statusCode < 500);
      });
      req.on("error", () => resolve(false));
      req.setTimeout(1000, () => {
        req.destroy();
        resolve(false);
      });
    });
    if (ok) return;
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error("vite preview did not become ready");
}

async function launchBrowser() {
  try {
    return await chromium.launch({ headless: true });
  } catch {
    const fallback =
      process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE ||
      "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    if (!fs.existsSync(fallback)) throw new Error("no browser available");
    return await chromium.launch({ headless: true, executablePath: fallback });
  }
}
