//! Local Surge module (`.sgmodule`) import, preview and atomic activation.
//!
//! Scope is deliberately narrow and stated up front: `[Rule]`, `[MITM]` host
//! scope, `[Script]` request/response hooks and basic header rewriting. The
//! preview never runs a script; it only reports what *would* happen. A module
//! can never trust the CA, widen the authorized capture hosts, or change the
//! system-proxy takeover state — those stay under separate explicit user
//! switches.

use std::collections::BTreeSet;

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};

use crate::https_debug::validate_exact_host;
use crate::script::{preview_script, ScriptPreview, ScriptStage, SCRIPT_MAX_BODY};

/// Manifest cap keeps the preview bounded.
pub const MAX_MODULE_BYTES: usize = 256 * 1024;
pub const MAX_MODULE_RULES: usize = 256;
pub const MAX_MODULE_SCRIPTS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleRuleKind {
    Domain,
    DomainSuffix,
    IpCidr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleRule {
    pub kind: ModuleRuleKind,
    pub value: String,
    pub target: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleScript {
    pub name: String,
    pub stage: ScriptStage,
    /// `None` means an inline script; `Some` means an external resource the
    /// user must explicitly confirm before the module can run.
    pub external: Option<String>,
    pub source: Option<String>,
    pub argument: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnsupportedLine {
    pub line: usize,
    pub text: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModuleManifest {
    pub name: String,
    pub description: Option<String>,
    pub rules: Vec<ModuleRule>,
    pub mitm_hosts: Vec<String>,
    pub scripts: Vec<ModuleScript>,
    pub unsupported: Vec<UnsupportedLine>,
    pub external_resources: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModulePreview {
    pub manifest: ModuleManifest,
    pub rule_lines: Vec<String>,
    pub script_previews: Vec<ScriptPreview>,
    /// Hosts the module asks to decrypt. These are *requests*, never grants:
    /// the user still has to authorize each exact host in the HTTPS debug
    /// settings, and only then does interception happen.
    pub requested_hosts: Vec<String>,
    pub unauthorized_hosts: Vec<String>,
    /// Capabilities that actually run when the module is enabled.
    pub effective: Vec<String>,
    /// Parsed and displayed, but deliberately not applied.
    pub preview_only: Vec<String>,
    /// Explicit status of `[Rule]` routing (preview only in this version).
    pub rule_status: String,
    /// Explicit status of declarative `[Header]` rewriting (unsupported).
    pub header_status: String,
    pub can_enable: bool,
    pub blockers: Vec<String>,
    pub warnings: Vec<String>,
}

/// Explicit statements shared by the preview and the enable confirmation so
/// the two can never disagree about what a module really does.
pub const RULE_PREVIEW_STATUS: &str =
    "仅预览，未生效：规则已解析并展示，但首版不会改变代理分流与实际出口。";
pub const HEADER_DECLARATIVE_STATUS: &str =
    "不支持：首版不支持 [Header] 声明式改写；请改用 [Script] 的 $done({ headers }) 改写。";

/// Categorized module capabilities: what will really run, what is only shown,
/// and the explicit status of the two sections people most often ask about.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModuleCapabilities {
    pub effective: Vec<String>,
    pub preview_only: Vec<String>,
    pub rule_status: String,
    pub header_status: String,
}

pub fn capabilities(manifest: &ModuleManifest) -> ModuleCapabilities {
    let mut effective = Vec::new();
    let request_scripts = manifest
        .scripts
        .iter()
        .filter(|script| script.stage == ScriptStage::Request && script.source.is_some())
        .count();
    let response_scripts = manifest
        .scripts
        .iter()
        .filter(|script| script.stage == ScriptStage::Response && script.source.is_some())
        .count();
    if (request_scripts + response_scripts) > 0 && !manifest.mitm_hosts.is_empty() {
        effective.push(format!(
            "HTTPS 解密与脚本执行范围：[MITM] 域名 {}（仍需在 HTTPS 调试中逐条授权后才解密）",
            manifest.mitm_hosts.join("、")
        ));
    }
    if request_scripts > 0 {
        effective.push(format!(
            "请求脚本 http-request ×{request_scripts}：可改写请求 Header/JSON，或返回本地 Mock"
        ));
    }
    if response_scripts > 0 {
        effective.push(format!(
            "响应脚本 http-response ×{response_scripts}：可改写响应 Header/JSON/状态码"
        ));
    }
    if effective.is_empty() {
        effective.push("无实际生效能力（启用后不会改变任何请求）".to_owned());
    }
    let mut preview_only = Vec::new();
    if !manifest.rules.is_empty() {
        preview_only.push(format!(
            "[Rule] {} 条路由规则仅预览，未生效（不改变实际出口）",
            manifest.rules.len()
        ));
    }
    ModuleCapabilities {
        effective,
        preview_only,
        rule_status: RULE_PREVIEW_STATUS.to_owned(),
        header_status: HEADER_DECLARATIVE_STATUS.to_owned(),
    }
}

/// Parse a module without executing anything.
pub fn parse_module(text: &str) -> Result<ModuleManifest, MeshError> {
    if text.len() > MAX_MODULE_BYTES {
        return Err(MeshError::with_context(
            ErrorCode::FrameTooLarge,
            format!("模块文件超过 {} 字节上限", MAX_MODULE_BYTES),
        ));
    }
    let mut manifest = ModuleManifest::default();
    let mut section = String::new();
    let mut line_number = 0usize;
    for raw in text.lines() {
        line_number += 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        // Surge metadata uses `#!name=...` / `#!desc=...`, which is not a
        // comment. Handle it before the comment skip below.
        if let Some(meta) = line.strip_prefix("#!") {
            if let Some((key, value)) = meta.split_once('=') {
                match key.trim().to_ascii_lowercase().as_str() {
                    "name" => manifest.name = value.trim().to_owned(),
                    "desc" | "description" => {
                        manifest.description = Some(value.trim().to_owned());
                    }
                    _ => {}
                }
            }
            continue;
        }
        if line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_ascii_lowercase();
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match (section.as_str(), key.as_str()) {
                ("metadata" | "general", "name") => manifest.name = value.to_owned(),
                ("metadata" | "general", "desc" | "description") => {
                    manifest.description = Some(value.to_owned());
                }
                _ => {}
            }
        }
        match section.as_str() {
            "rule" => parse_rule(&mut manifest, line, line_number)?,
            "mitm" => parse_mitm(&mut manifest, line, line_number)?,
            "script" => parse_script(&mut manifest, line, line_number)?,
            "header" | "header-rewrite" => {
                // Basic header rewriting lives in scripts in this build; a
                // standalone header section is reported instead of ignored.
                manifest.unsupported.push(UnsupportedLine {
                    line: line_number,
                    text: line.to_owned(),
                    reason: HEADER_DECLARATIVE_STATUS.to_owned(),
                });
            }
            "url" | "rewrite" | "map" | "host" | "hostname" => {
                manifest.unsupported.push(UnsupportedLine {
                    line: line_number,
                    text: line.to_owned(),
                    reason: format!("[{}] 段首版不支持；URL/Body 改写待后续阶段", section),
                });
            }
            "" => {
                manifest.unsupported.push(UnsupportedLine {
                    line: line_number,
                    text: line.to_owned(),
                    reason: "行出现在任何段之前".to_owned(),
                });
            }
            other => {
                manifest.unsupported.push(UnsupportedLine {
                    line: line_number,
                    text: line.to_owned(),
                    reason: format!("[{}] 段不在首版兼容范围", other),
                });
            }
        }
    }
    if manifest.name.trim().is_empty() {
        manifest.name = "未命名模块".to_owned();
    }
    // External resources are collected so the UI can demand explicit consent.
    for script in &manifest.scripts {
        if let Some(url) = &script.external {
            if !manifest.external_resources.contains(url) {
                manifest.external_resources.push(url.clone());
            }
        }
    }
    if manifest.rules.len() > MAX_MODULE_RULES {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("模块规则超过 {MAX_MODULE_RULES} 条上限"),
        ));
    }
    if manifest.scripts.len() > MAX_MODULE_SCRIPTS {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("模块脚本超过 {MAX_MODULE_SCRIPTS} 个上限"),
        ));
    }
    Ok(manifest)
}

fn parse_rule(
    manifest: &mut ModuleManifest,
    line: &str,
    line_number: usize,
) -> Result<(), MeshError> {
    let mut parts = line.splitn(4, ',').map(str::trim);
    let kind = parts.next().unwrap_or_default();
    let value = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let normalized = match kind.to_ascii_uppercase().as_str() {
        "DOMAIN" => ModuleRuleKind::Domain,
        "DOMAIN-SUFFIX" => ModuleRuleKind::DomainSuffix,
        "IP-CIDR" => ModuleRuleKind::IpCidr,
        other => {
            manifest.unsupported.push(UnsupportedLine {
                line: line_number,
                text: line.to_owned(),
                reason: format!("规则类型 {other} 暂不支持；只覆盖 DOMAIN、DOMAIN-SUFFIX、IP-CIDR"),
            });
            return Ok(());
        }
    };
    if value.is_empty() || target.is_empty() {
        manifest.unsupported.push(UnsupportedLine {
            line: line_number,
            text: line.to_owned(),
            reason: "规则缺少匹配值或出口".to_owned(),
        });
        return Ok(());
    }
    manifest.rules.push(ModuleRule {
        kind: normalized,
        value: value.to_owned(),
        target: target.to_owned(),
        line: line_number,
    });
    Ok(())
}

fn parse_mitm(
    manifest: &mut ModuleManifest,
    line: &str,
    line_number: usize,
) -> Result<(), MeshError> {
    let (key, value) = match line.split_once('=') {
        Some(pair) => pair,
        None => {
            manifest.unsupported.push(UnsupportedLine {
                line: line_number,
                text: line.to_owned(),
                reason: "[MITM] 行缺少 key=value".to_owned(),
            });
            return Ok(());
        }
    };
    match key.trim().to_ascii_lowercase().as_str() {
        "hostname" | "host" => {
            for host in value.split(',').map(str::trim).filter(|h| !h.is_empty()) {
                if host.contains('*') {
                    manifest.unsupported.push(UnsupportedLine {
                        line: line_number,
                        text: line.to_owned(),
                        reason: "通配符域名不支持；MeshVia 只接受精确域名".to_owned(),
                    });
                    continue;
                }
                if let Err(error) = validate_exact_host(host) {
                    manifest.unsupported.push(UnsupportedLine {
                        line: line_number,
                        text: line.to_owned(),
                        reason: error
                            .context
                            .clone()
                            .unwrap_or_else(|| "域名不合法".to_owned()),
                    });
                    continue;
                }
                if !manifest.mitm_hosts.iter().any(|entry| entry == host) {
                    manifest.mitm_hosts.push(host.to_owned());
                }
            }
            Ok(())
        }
        "ca-passphrase" | "ca-p12" => {
            manifest.unsupported.push(UnsupportedLine {
                line: line_number,
                text: "<已隐藏>".to_owned(),
                reason: "模块不得提供或替换 CA；MeshVia 只使用本机生成的调试 CA".to_owned(),
            });
            Ok(())
        }
        other => {
            manifest.unsupported.push(UnsupportedLine {
                line: line_number,
                text: line.to_owned(),
                reason: format!("[MITM] 字段 {other} 暂不支持"),
            });
            Ok(())
        }
    }
}

fn parse_script(
    manifest: &mut ModuleManifest,
    line: &str,
    line_number: usize,
) -> Result<(), MeshError> {
    let (kind, value) = match line.split_once('=') {
        Some(pair) => pair,
        None => {
            manifest.unsupported.push(UnsupportedLine {
                line: line_number,
                text: line.to_owned(),
                reason: "[Script] 行缺少 type=...".to_owned(),
            });
            return Ok(());
        }
    };
    let stage = match kind.trim().to_ascii_lowercase().as_str() {
        "http-request" => ScriptStage::Request,
        "http-response" => ScriptStage::Response,
        other => {
            manifest.unsupported.push(UnsupportedLine {
                line: line_number,
                text: line.to_owned(),
                reason: format!("脚本类型 {other} 暂不支持；只覆盖 http-request 与 http-response"),
            });
            return Ok(());
        }
    };
    // Surge syntax: type=script-path,script-name,argument
    //
    // An inline script legitimately contains commas (`$done({ headers:
    // Object.assign({}, $request.headers, {...}) })`). Splitting naively on
    // every comma truncates it and the rewrite silently does nothing, so split
    // only on commas at brace/paren/bracket depth 0 and outside string literals.
    let fields = split_top_level(value, ',');
    let location = fields.first().map(|field| field.trim()).unwrap_or_default();
    let name = fields.get(1).map(|field| field.trim()).unwrap_or_default();
    let argument = fields
        .get(2)
        .map(|field| field.trim().to_owned())
        .filter(|value| !value.is_empty());
    if location.is_empty() {
        manifest.unsupported.push(UnsupportedLine {
            line: line_number,
            text: line.to_owned(),
            reason: "脚本缺少路径或内联内容".to_owned(),
        });
        return Ok(());
    }
    let is_external = location.starts_with("http://") || location.starts_with("https://");
    let is_inline = location.contains('\n')
        || location.starts_with("function")
        || location.starts_with("var ")
        || location.starts_with("let ")
        || location.starts_with("const ")
        || location.starts_with("if ")
        || location.starts_with("if(")
        || location.starts_with("try")
        || location.starts_with("(function")
        || location.starts_with("(function()")
        || location.starts_with("$done");
    let script = ModuleScript {
        name: if name.is_empty() {
            format!("script-{line_number}")
        } else {
            name.to_owned()
        },
        stage,
        external: is_external.then(|| location.to_owned()),
        source: if is_external {
            None
        } else if is_inline {
            Some(location.to_owned())
        } else {
            // A relative path requires filesystem access, which the first
            // version deliberately does not grant.
            manifest.unsupported.push(UnsupportedLine {
                line: line_number,
                text: line.to_owned(),
                reason: "首版不读取模块旁边的本地脚本文件；请改用内联脚本或 HTTPS 外部脚本"
                    .to_owned(),
            });
            return Ok(());
        },
        argument,
        line: line_number,
    };
    if let Some(source) = &script.source {
        if source.len() > SCRIPT_MAX_BODY {
            manifest.unsupported.push(UnsupportedLine {
                line: line_number,
                text: line.to_owned(),
                reason: format!("脚本超过 {} 字节上限", SCRIPT_MAX_BODY),
            });
            return Ok(());
        }
    }
    manifest.scripts.push(script);
    Ok(())
}

/// Split on `separator` only at nesting depth 0 and outside quotes, so an
/// inline JavaScript body keeps its own commas intact.
fn split_top_level(value: &str, separator: char) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match quote {
            Some(active) => {
                if ch == '\\' {
                    escaped = true;
                    current.push(ch);
                    continue;
                }
                if ch == active {
                    quote = None;
                }
                current.push(ch);
            }
            None => match ch {
                '"' | '\'' | '`' => {
                    quote = Some(ch);
                    current.push(ch);
                }
                '{' | '(' | '[' => {
                    depth += 1;
                    current.push(ch);
                }
                '}' | ')' | ']' => {
                    depth -= 1;
                    current.push(ch);
                }
                ch if ch == separator && depth <= 0 => {
                    fields.push(current.trim().to_owned());
                    current.clear();
                }
                _ => current.push(ch),
            },
        }
    }
    fields.push(current.trim().to_owned());
    fields
}

/// Build the preview shown before anything is activated. `authorized_hosts` is
/// the user's current HTTPS-debug allow list; the preview shows which module
/// hosts are still unapproved instead of granting them.
pub fn preview(manifest: &ModuleManifest, authorized_hosts: &[String]) -> ModulePreview {
    let requested = manifest.mitm_hosts.clone();
    let authorized: BTreeSet<&String> = authorized_hosts.iter().collect();
    let unauthorized_hosts = requested
        .iter()
        .filter(|host| !authorized.contains(host))
        .cloned()
        .collect::<Vec<_>>();
    let script_previews = manifest
        .scripts
        .iter()
        .map(|script| {
            preview_script(
                &script.name,
                script.stage,
                script.source.as_deref().unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    let mut blockers = Vec::new();
    let mut warnings = Vec::new();
    if !manifest.external_resources.is_empty() {
        blockers.push(format!(
            "模块引用 {} 个外部脚本，需逐条确认后才能运行。",
            manifest.external_resources.len()
        ));
    }
    for script in &manifest.scripts {
        if script.source.is_none() && script.external.is_none() {
            blockers.push(format!(
                "脚本「{}」没有可执行内容，模块不能启用。",
                script.name
            ));
        }
    }
    if !unauthorized_hosts.is_empty() {
        warnings.push(format!(
            "{} 个域名尚未在 HTTPS 调试中授权，模块启用了也不会解密它们。",
            unauthorized_hosts.len()
        ));
    }
    if !manifest.unsupported.is_empty() {
        warnings.push(format!(
            "{} 行不支持，已列出但不执行。",
            manifest.unsupported.len()
        ));
    }
    let rule_lines = manifest
        .rules
        .iter()
        .map(|rule| {
            let kind = match rule.kind {
                ModuleRuleKind::Domain => "DOMAIN",
                ModuleRuleKind::DomainSuffix => "DOMAIN-SUFFIX",
                ModuleRuleKind::IpCidr => "IP-CIDR",
            };
            format!("{kind},{} → {}", rule.value, rule.target)
        })
        .collect::<Vec<_>>();
    let capabilities = capabilities(manifest);
    ModulePreview {
        manifest: manifest.clone(),
        rule_lines,
        script_previews,
        requested_hosts: requested,
        unauthorized_hosts,
        effective: capabilities.effective,
        preview_only: capabilities.preview_only,
        rule_status: capabilities.rule_status,
        header_status: capabilities.header_status,
        can_enable: blockers.is_empty(),
        blockers,
        warnings,
    }
}

/// One installed module plus its effective state. Disabled modules keep their
/// definition so re-enabling is atomic and does not need a re-import.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledModule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub manifest: ModuleManifest,
    /// Hosts the user explicitly authorized for this module's external scripts.
    pub approved_external: Vec<String>,
    pub imported_at_ms: u64,
    pub error: Option<String>,
}

/// The set of enabled modules, replaced wholesale on every change so a failed
/// activation keeps the previously active set.
#[derive(Debug, Clone, Default)]
pub struct ModuleRegistry {
    installed: Vec<InstalledModule>,
    active: Vec<InstalledModule>,
}

impl ModuleRegistry {
    pub fn installed(&self) -> &[InstalledModule] {
        &self.installed
    }

    pub fn active(&self) -> &[InstalledModule] {
        &self.active
    }

    pub fn upsert(&mut self, module: InstalledModule) {
        match self
            .installed
            .iter_mut()
            .find(|entry| entry.id == module.id)
        {
            Some(existing) => *existing = module,
            None => self.installed.push(module),
        }
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.installed.len();
        self.installed.retain(|entry| entry.id != id);
        let changed = self.installed.len() != before;
        if changed {
            // Removing from the active set is not a side effect a failed
            // operation can leave half-done: recompute from scratch.
            let _ = self.recompute();
        }
        changed
    }

    /// Atomic activation: compute the next active set, and only commit it when
    /// every enabled module is runnable. A failure leaves the previous set in
    /// place so new requests keep the old behaviour.
    pub fn recompute(&mut self) -> Result<(), MeshError> {
        let mut next = Vec::new();
        for module in self.installed.iter().filter(|entry| entry.enabled) {
            let preview = preview(&module.manifest, &module.manifest.mitm_hosts);
            if !preview.blockers.is_empty() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!(
                        "模块「{}」无法启用：{}",
                        module.name,
                        preview.blockers.join("；")
                    ),
                ));
            }
            let mut active = module.clone();
            active.error = None;
            next.push(active);
        }
        self.active = next;
        Ok(())
    }

    /// The modules that would rewrite this host, in order.
    pub fn modules_for_host(&self, host: &str) -> Vec<InstalledModule> {
        self.active
            .iter()
            .filter(|module| module.manifest.mitm_hosts.iter().any(|h| h == host))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
#!name=示例模块
#!desc=用于验收的本地模块

[Rule]
DOMAIN,app.test.local,PROXY
DOMAIN-SUFFIX,test.local,DIRECT
IP-CIDR,10.0.0.0/8,DIRECT
USER-AGENT,foo*,DIRECT

[MITM]
hostname = app.test.local, other.test.local

[Script]
http-request = $done({ headers: { "X-Test": "1" } });, rew.js
http-response = https://example.com/rew.js, resp.js
"#;

    #[test]
    fn sample_module_parses_supported_sections() {
        let manifest = parse_module(SAMPLE).unwrap();
        assert_eq!(manifest.name, "示例模块");
        assert_eq!(manifest.rules.len(), 3);
        assert_eq!(manifest.mitm_hosts.len(), 2);
        assert_eq!(manifest.scripts.len(), 2);
        // USER-AGENT is reported, not silently dropped.
        assert!(manifest
            .unsupported
            .iter()
            .any(|line| line.reason.contains("USER-AGENT")));
        // The request script is inline, the response script is external.
        assert!(manifest.scripts[0].source.is_some());
        assert_eq!(
            manifest.scripts[1].external.as_deref(),
            Some("https://example.com/rew.js")
        );
        assert_eq!(manifest.external_resources.len(), 1);
    }

    #[test]
    fn wildcard_mitm_hosts_are_refused() {
        let manifest = parse_module("[MITM]\nhostname = *.test.local\n").unwrap();
        assert!(manifest.mitm_hosts.is_empty());
        assert!(manifest
            .unsupported
            .iter()
            .any(|line| line.reason.contains("通配符")));
    }

    #[test]
    fn module_cannot_supply_its_own_ca() {
        let manifest = parse_module("[MITM]\nca-passphrase = hunter2\n").unwrap();
        assert!(manifest
            .unsupported
            .iter()
            .any(|line| line.reason.contains("不得提供或替换 CA")));
        // The secret never appears in the reported text.
        assert!(!manifest
            .unsupported
            .iter()
            .any(|line| line.text.contains("hunter2")));
    }

    #[test]
    fn preview_reports_unauthorized_hosts_without_granting_them() {
        let manifest = parse_module(SAMPLE).unwrap();
        let preview = preview(&manifest, &["app.test.local".to_owned()]);
        assert_eq!(preview.requested_hosts.len(), 2);
        assert_eq!(
            preview.unauthorized_hosts,
            vec!["other.test.local".to_owned()]
        );
    }

    #[test]
    fn preview_classifies_effective_preview_only_and_unsupported() {
        let manifest = parse_module(
            "[Rule]\nDOMAIN,app.test.local,PROXY\n[Header]\nX-Test: 1\n[Script]\nhttp-request = $done({});, a.js\n",
        )
        .unwrap();
        let preview = preview(&manifest, &[]);
        // The inline request script is the only real capability.
        assert!(preview
            .effective
            .iter()
            .any(|line| line.contains("请求脚本 http-request")));
        // `[Rule]` is explicitly preview-only, never applied.
        assert!(preview.rule_status.contains("仅预览，未生效"));
        assert!(preview
            .preview_only
            .iter()
            .any(|line| line.contains("[Rule]") && line.contains("仅预览，未生效")));
        // `[Header]` declarative rewriting is explicitly unsupported.
        assert!(preview.header_status.contains("不支持"));
        assert!(manifest
            .unsupported
            .iter()
            .any(|line| line.reason.contains("[Header]") && line.reason.contains("不支持")));
    }

    #[test]
    fn preview_never_claims_an_effect_for_rule_only_modules() {
        let manifest = parse_module("[Rule]\nDOMAIN,app.test.local,PROXY\n").unwrap();
        let preview = preview(&manifest, &["app.test.local".to_owned()]);
        assert!(preview
            .effective
            .iter()
            .any(|line| line.contains("无实际生效能力")));
        assert!(preview.can_enable);
    }

    #[test]
    fn external_scripts_block_activation_until_approved() {
        let manifest = parse_module(SAMPLE).unwrap();
        let preview = preview(&manifest, &[]);
        assert!(!preview.can_enable);
        assert!(preview.blockers[0].contains("外部脚本"));
    }

    #[test]
    fn local_modules_are_activatable() {
        let manifest = parse_module(
            "[MITM]\nhostname = app.test.local\n[Script]\nhttp-request = $done({});, a.js\n",
        )
        .unwrap();
        let preview = preview(&manifest, &[]);
        assert!(preview.can_enable, "{:?}", preview.blockers);
    }

    #[test]
    fn failed_activation_keeps_the_previous_set() {
        let good = InstalledModule {
            id: "good".to_owned(),
            name: "可用模块".to_owned(),
            enabled: true,
            manifest: parse_module(
                "[MITM]\nhostname = app.test.local\n[Script]\nhttp-request = $done({});, a.js\n",
            )
            .unwrap(),
            approved_external: Vec::new(),
            imported_at_ms: 1,
            error: None,
        };
        let mut registry = ModuleRegistry::default();
        registry.upsert(good);
        registry.recompute().unwrap();
        assert_eq!(registry.active().len(), 1);

        // A module with an external script cannot activate.
        registry.upsert(InstalledModule {
            id: "external".to_owned(),
            name: "外部脚本模块".to_owned(),
            enabled: true,
            manifest: parse_module(
                "[MITM]\nhostname = app.test.local\n[Script]\nhttp-request = https://x/a.js, a.js\n",
            )
            .unwrap(),
            approved_external: Vec::new(),
            imported_at_ms: 2,
            error: None,
        });
        assert!(registry.recompute().is_err());
        // The previously active set is untouched.
        assert_eq!(registry.active().len(), 1);
        assert_eq!(registry.active()[0].id, "good");
    }

    #[test]
    fn disabling_removes_a_module_from_the_active_set() {
        let mut registry = ModuleRegistry::default();
        registry.upsert(InstalledModule {
            id: "m".to_owned(),
            name: "m".to_owned(),
            enabled: true,
            manifest: parse_module(
                "[MITM]\nhostname = app.test.local\n[Script]\nhttp-request = $done({});, a.js\n",
            )
            .unwrap(),
            approved_external: Vec::new(),
            imported_at_ms: 1,
            error: None,
        });
        registry.recompute().unwrap();
        assert_eq!(registry.modules_for_host("app.test.local").len(), 1);
        registry.remove("m");
        assert!(registry.modules_for_host("app.test.local").is_empty());
    }

    #[test]
    fn unsupported_sections_are_listed_not_silently_dropped() {
        let manifest = parse_module("[URL Rewrite]\n^http://a http://b\n[Map Local]\n").unwrap();
        assert!(!manifest.unsupported.is_empty());
    }

    #[test]
    fn oversized_module_is_rejected() {
        let text = "x".repeat(MAX_MODULE_BYTES + 1);
        assert!(parse_module(&text).is_err());
    }
}
