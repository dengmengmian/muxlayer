use crate::models::provider::{CreateProviderInput, UpdateProviderInput};
use crate::storage::generated_provider_catalog as catalog;

const MIMO_PAYG_BASE_URL: &str = catalog::MIMO_PAYG_BASE_URL;
const MIMO_PAYG_ANTHROPIC_URL: &str = catalog::MIMO_PAYG_ANTHROPIC_URL;
#[cfg(test)]
const MIMO_TOKEN_PLAN_BASE_URL: &str = catalog::MIMO_TOKEN_PLAN_DEFAULT_BASE_URL;
#[cfg(test)]
const MIMO_TOKEN_PLAN_ANTHROPIC_URL: &str = catalog::MIMO_TOKEN_PLAN_DEFAULT_ANTHROPIC_URL;
const DEEPSEEK_BASE_URL: &str = catalog::DEEPSEEK_BASE_URL;
const DEEPSEEK_ANTHROPIC_URL: &str = catalog::DEEPSEEK_ANTHROPIC_URL;
const DEEPSEEK_RESPONSES_URL: &str = catalog::DEEPSEEK_RESPONSES_URL;
const DEEPSEEK_SUPPORTED_MODELS: &str = catalog::DEEPSEEK_SUPPORTED_MODELS_JSON;
const DEEPSEEK_REASONING_MODEL: &str = catalog::DEEPSEEK_REASONING_MODEL;

#[derive(Debug, Clone, PartialEq, Eq)]
struct EndpointUrls {
    base_url: String,
    anthropic_base_url: String,
}

pub fn apply_to_create_input(input: &mut CreateProviderInput) {
    // 空字符串等价于未配置，避免把 "" 当作有效端点写进协议判断。
    if input
        .anthropic_base_url
        .as_deref()
        .is_some_and(|url| url.trim().is_empty())
    {
        input.anthropic_base_url = None;
    }
    if input
        .responses_base_url
        .as_deref()
        .is_some_and(|url| url.trim().is_empty())
    {
        input.responses_base_url = None;
    }
    if let Some(urls) = endpoints_for_provider_key(
        &input.provider_type,
        input.api_key.as_deref(),
        Some(&input.base_url),
        input.anthropic_base_url.as_deref(),
    ) {
        if should_replace_mimo_url(&input.base_url) {
            input.base_url = urls.base_url;
        }
        if input
            .anthropic_base_url
            .as_deref()
            .is_none_or(should_replace_mimo_url)
        {
            input.anthropic_base_url = Some(urls.anthropic_base_url);
        }
        input.protocol = ensure_protocol(&input.protocol, "anthropic_messages");
    } else if is_deepseek_provider_type(&input.provider_type) {
        let official_base = should_replace_deepseek_url(&input.base_url);
        if official_base {
            input.base_url = DEEPSEEK_BASE_URL.to_string();
        }
        if official_base
            && input
                .anthropic_base_url
                .as_deref()
                .is_none_or(should_replace_deepseek_url)
        {
            input.anthropic_base_url = Some(DEEPSEEK_ANTHROPIC_URL.to_string());
        }
        if official_base
            && input
                .responses_base_url
                .as_deref()
                .is_none_or(should_replace_deepseek_url)
        {
            input.responses_base_url = Some(DEEPSEEK_RESPONSES_URL.to_string());
        }
        let has_responses_endpoint = input.responses_base_url.is_some();
        if official_base
            && input
                .reasoning_model
                .as_deref()
                .is_none_or(|model| model.trim().is_empty())
        {
            input.reasoning_model = Some(DEEPSEEK_REASONING_MODEL.to_string());
        }
        if official_base
            && input
                .supported_models
                .as_deref()
                .is_none_or(|models| models.trim().is_empty())
        {
            input.supported_models = Some(DEEPSEEK_SUPPORTED_MODELS.to_string());
        }
        input.protocol = ensure_protocol(&input.protocol, "anthropic_messages");
        if has_responses_endpoint {
            input.protocol = ensure_protocol(&input.protocol, "openai_responses");
        }
    }
}

pub fn apply_to_update_input(
    provider_type: &str,
    effective_api_key: Option<&str>,
    current_base_url: &str,
    current_anthropic_base_url: Option<&str>,
    current_protocol: &str,
    current_responses_base_url: Option<&str>,
    input: &mut UpdateProviderInput,
) {
    let base_candidate = input.base_url.as_deref().unwrap_or(current_base_url);
    let anthropic_candidate = input
        .anthropic_base_url
        .as_deref()
        .or(current_anthropic_base_url);
    if let Some(urls) = endpoints_for_provider_key(
        provider_type,
        effective_api_key,
        Some(base_candidate),
        anthropic_candidate,
    ) {
        if should_replace_mimo_url(base_candidate) {
            input.base_url = Some(urls.base_url);
        }
        if anthropic_candidate.is_none_or(should_replace_mimo_url) {
            input.anthropic_base_url = Some(urls.anthropic_base_url);
        }
        let protocol = input.protocol.as_deref().unwrap_or(current_protocol);
        input.protocol = Some(ensure_protocol(protocol, "anthropic_messages"));
    } else if is_deepseek_provider_type(provider_type) {
        let base_candidate = input.base_url.as_deref().unwrap_or(current_base_url);
        let replace_base = should_replace_deepseek_url(base_candidate);
        if replace_base {
            input.base_url = Some(DEEPSEEK_BASE_URL.to_string());
        }
        if replace_base {
            // 官方端点：只规整官方占位值，尊重显式清空（Some("")），不强行补回。
            if input
                .anthropic_base_url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty() && should_replace_deepseek_url(url))
            {
                input.anthropic_base_url = Some(DEEPSEEK_ANTHROPIC_URL.to_string());
            } else if input.anthropic_base_url.is_none()
                && current_anthropic_base_url.is_some_and(is_official_deepseek_url)
            {
                // 没有显式传值时保持现状（不清空也不改写）。
            }
            if input
                .responses_base_url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty() && should_replace_deepseek_url(url))
            {
                input.responses_base_url = Some(DEEPSEEK_RESPONSES_URL.to_string());
            }
        } else {
            // 自定义 Base URL：清掉遗留的官方 Anthropic / Responses 端点，
            // 避免请求绕过自定义代理直连 api.deepseek.com 并把 key 发过去。
            let responses_candidate = input
                .responses_base_url
                .as_deref()
                .or(current_responses_base_url);
            if responses_candidate.is_some_and(is_official_deepseek_url) {
                input.responses_base_url = Some(String::new());
            }
            let anthropic_candidate = input
                .anthropic_base_url
                .as_deref()
                .or(current_anthropic_base_url);
            if anthropic_candidate.is_some_and(is_official_deepseek_url) {
                input.anthropic_base_url = Some(String::new());
            }
        }
        let responses_effective = match input.responses_base_url.as_deref() {
            Some(url) if url.trim().is_empty() => None,
            Some(url) => Some(url),
            None => current_responses_base_url.filter(|url| !url.trim().is_empty()),
        };
        let protocol = input.protocol.as_deref().unwrap_or(current_protocol);
        let protocol = ensure_protocol(protocol, "anthropic_messages");
        // 用户显式取消勾选 openai_responses 时不再因端点存在被强行加回；
        // 端点已清空时同步移除协议。
        let protocol = if responses_effective.is_some() {
            protocol
        } else {
            remove_protocol(&protocol, "openai_responses")
        };
        input.protocol = Some(protocol);
    }
}

fn is_official_deepseek_url(url: &str) -> bool {
    let url = url.trim().trim_end_matches('/');
    !url.is_empty()
        && (url == DEEPSEEK_BASE_URL
            || url == DEEPSEEK_ANTHROPIC_URL
            || url == DEEPSEEK_RESPONSES_URL)
}

fn remove_protocol(protocol: &str, unwanted: &str) -> String {
    let mut protocols: Vec<String> =
        serde_json::from_str(protocol).unwrap_or_else(|_| vec![protocol.to_string()]);
    protocols.retain(|p| p != unwanted);
    serde_json::to_string(&protocols).unwrap_or_else(|_| protocol.to_string())
}

fn endpoints_for_provider_key(
    provider_type: &str,
    api_key: Option<&str>,
    base_url: Option<&str>,
    anthropic_base_url: Option<&str>,
) -> Option<EndpointUrls> {
    if !is_mimo_provider_type(provider_type) {
        return None;
    }
    let key = first_api_key(api_key?)?;
    if key.starts_with("tp-") {
        let region = preferred_token_plan_region(base_url, anthropic_base_url);
        Some(token_plan_urls(region))
    } else if key.starts_with("sk-") {
        Some(EndpointUrls {
            base_url: MIMO_PAYG_BASE_URL.to_string(),
            anthropic_base_url: MIMO_PAYG_ANTHROPIC_URL.to_string(),
        })
    } else {
        None
    }
}

fn is_mimo_provider_type(provider_type: &str) -> bool {
    let pt = provider_type.trim().to_lowercase();
    pt == "mimo" || pt == "xiaomi" || pt.contains("mimo")
}

fn is_deepseek_provider_type(provider_type: &str) -> bool {
    provider_type.trim().eq_ignore_ascii_case("deepseek")
}

fn should_replace_mimo_url(url: &str) -> bool {
    let url = url.trim();
    url.is_empty()
        || url == MIMO_PAYG_BASE_URL
        || url == MIMO_PAYG_ANTHROPIC_URL
        || token_plan_region_from_url(url).is_some()
}

fn token_plan_urls(region: &str) -> EndpointUrls {
    if let Some((_, base_url, anthropic_base_url)) = catalog::MIMO_TOKEN_PLAN_ENDPOINTS
        .iter()
        .find(|(candidate, _, _)| *candidate == region)
    {
        return EndpointUrls {
            base_url: (*base_url).to_string(),
            anthropic_base_url: (*anthropic_base_url).to_string(),
        };
    }
    token_plan_urls("cn")
}

fn preferred_token_plan_region(
    base_url: Option<&str>,
    anthropic_base_url: Option<&str>,
) -> &'static str {
    let base_region = base_url.and_then(token_plan_region_from_url);
    let anthropic_region = anthropic_base_url.and_then(token_plan_region_from_url);
    if let Some(region) = base_region {
        if region != "cn" || anthropic_region.is_none() {
            return region;
        }
    }
    anthropic_region.or(base_region).unwrap_or("cn")
}

fn token_plan_region_from_url(url: &str) -> Option<&'static str> {
    let normalized = url.trim().trim_end_matches('/').to_ascii_lowercase();
    catalog::MIMO_TOKEN_PLAN_ENDPOINTS
        .iter()
        .find(|(_, base_url, anthropic_base_url)| {
            normalized == base_url.to_ascii_lowercase()
                || normalized == anthropic_base_url.to_ascii_lowercase()
        })
        .map(|(region, _, _)| *region)
}

fn should_replace_deepseek_url(url: &str) -> bool {
    let url = url.trim();
    url.is_empty() || url == DEEPSEEK_BASE_URL || url == DEEPSEEK_ANTHROPIC_URL
}

fn first_api_key(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if value.starts_with('[') {
        if let Ok(keys) = serde_json::from_str::<Vec<String>>(value) {
            return keys
                .into_iter()
                .find(|key| !key.trim().is_empty())
                .map(|key| key.trim().to_string());
        }
    }
    Some(value.to_string())
}

fn ensure_protocol(protocol: &str, wanted: &str) -> String {
    let mut protocols = serde_json::from_str::<Vec<String>>(protocol)
        .unwrap_or_else(|_| vec![protocol.to_string()]);
    if !protocols.iter().any(|p| p == wanted) {
        protocols.push(wanted.to_string());
    }
    serde_json::to_string(&protocols).unwrap_or_else(|_| protocol.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(api_key: &str) -> CreateProviderInput {
        CreateProviderInput {
            requires_api_key: None,
            name: "MiMo".into(),
            provider_type: "mimo".into(),
            base_url: MIMO_PAYG_BASE_URL.into(),
            api_key: Some(api_key.into()),
            default_model: "mimo-v2.5-pro".into(),
            reasoning_model: Some("mimo-v2.5-pro".into()),
            supported_models: None,
            model_mapping: None,
            extra_headers: None,
            anthropic_base_url: Some(MIMO_PAYG_ANTHROPIC_URL.into()),
            responses_base_url: None,
            protocol: "openai_chat_completions".into(),
            timeout_seconds: Some(120),
            auto_cache_control: Some(true),
            model_capabilities: None,
            provider_quirks: None,
            body_filter_enabled: None,
            thinking_rectifier_enabled: None,
            error_mapper_enabled: None,
            model_degradation_chain: None,
            model_context_windows: None,
            enabled: Some(true),
        }
    }

    #[test]
    fn token_plan_key_uses_token_plan_hosts() {
        let mut input = input("tp-xxxxx");
        apply_to_create_input(&mut input);
        assert_eq!(input.base_url, MIMO_TOKEN_PLAN_BASE_URL);
        assert_eq!(
            input.anthropic_base_url.as_deref(),
            Some(MIMO_TOKEN_PLAN_ANTHROPIC_URL)
        );
        assert!(input.protocol.contains("anthropic_messages"));
    }

    #[test]
    fn token_plan_sgp_base_url_is_preserved_and_anthropic_matches_region() {
        let mut input = input("tp-xxxxx");
        input.base_url = "https://token-plan-sgp.xiaomimimo.com/v1".into();
        input.anthropic_base_url = None;
        apply_to_create_input(&mut input);
        assert_eq!(input.base_url, "https://token-plan-sgp.xiaomimimo.com/v1");
        assert_eq!(
            input.anthropic_base_url.as_deref(),
            Some("https://token-plan-sgp.xiaomimimo.com/anthropic")
        );
    }

    #[test]
    fn token_plan_ams_anthropic_url_drives_matching_chat_url() {
        let mut input = input("tp-xxxxx");
        input.base_url = MIMO_TOKEN_PLAN_BASE_URL.into();
        input.anthropic_base_url = Some("https://token-plan-ams.xiaomimimo.com/anthropic".into());
        apply_to_create_input(&mut input);
        assert_eq!(input.base_url, "https://token-plan-ams.xiaomimimo.com/v1");
        assert_eq!(
            input.anthropic_base_url.as_deref(),
            Some("https://token-plan-ams.xiaomimimo.com/anthropic")
        );
    }

    #[test]
    fn payg_key_uses_regular_hosts() {
        let mut input = input("sk-xxxxx");
        input.base_url = MIMO_TOKEN_PLAN_BASE_URL.into();
        input.anthropic_base_url = Some(MIMO_TOKEN_PLAN_ANTHROPIC_URL.into());
        apply_to_create_input(&mut input);
        assert_eq!(input.base_url, MIMO_PAYG_BASE_URL);
        assert_eq!(
            input.anthropic_base_url.as_deref(),
            Some(MIMO_PAYG_ANTHROPIC_URL)
        );
    }

    #[test]
    fn custom_mimo_proxy_is_preserved() {
        let mut input = input("tp-xxxxx");
        input.base_url = "https://proxy.example.com/v1".into();
        input.anthropic_base_url = Some("https://proxy.example.com/anthropic".into());
        apply_to_create_input(&mut input);
        assert_eq!(input.base_url, "https://proxy.example.com/v1");
        assert_eq!(
            input.anthropic_base_url.as_deref(),
            Some("https://proxy.example.com/anthropic")
        );
    }

    #[test]
    fn json_key_array_uses_first_key() {
        let mut input = input(r#"["tp-first","sk-second"]"#);
        apply_to_create_input(&mut input);
        assert_eq!(input.base_url, MIMO_TOKEN_PLAN_BASE_URL);
    }

    #[test]
    fn update_preserves_existing_custom_proxy() {
        let mut input = UpdateProviderInput {
            requires_api_key: None,
            clear_fields: Vec::new(),
            name: Some("Renamed".into()),
            provider_type: None,
            base_url: None,
            api_key: None,
            default_model: None,
            reasoning_model: None,
            supported_models: None,
            model_mapping: None,
            extra_headers: None,
            anthropic_base_url: None,
            responses_base_url: None,
            auto_cache_control: None,
            model_capabilities: None,
            provider_quirks: None,
            body_filter_enabled: None,
            thinking_rectifier_enabled: None,
            error_mapper_enabled: None,
            model_degradation_chain: None,
            model_context_windows: None,
            protocol: None,
            timeout_seconds: None,
            enabled: None,
        };
        apply_to_update_input(
            "mimo",
            Some("tp-xxxxx"),
            "https://proxy.example.com/v1",
            Some("https://proxy.example.com/anthropic"),
            r#"["openai_chat_completions"]"#,
            None,
            &mut input,
        );
        assert_eq!(input.base_url, None);
        assert_eq!(input.anthropic_base_url, None);
        assert_eq!(
            input.protocol.as_deref(),
            Some(r#"["openai_chat_completions","anthropic_messages"]"#)
        );
    }

    #[test]
    fn update_preserves_existing_anthropic_protocol() {
        let mut input = UpdateProviderInput {
            requires_api_key: None,
            clear_fields: Vec::new(),
            name: Some("Renamed".into()),
            provider_type: None,
            base_url: None,
            api_key: None,
            default_model: None,
            reasoning_model: None,
            supported_models: None,
            model_mapping: None,
            extra_headers: None,
            anthropic_base_url: None,
            responses_base_url: None,
            auto_cache_control: None,
            model_capabilities: None,
            provider_quirks: None,
            body_filter_enabled: None,
            thinking_rectifier_enabled: None,
            error_mapper_enabled: None,
            model_degradation_chain: None,
            model_context_windows: None,
            protocol: Some(r#"["openai_chat_completions","anthropic_messages"]"#.into()),
            timeout_seconds: None,
            enabled: None,
        };
        apply_to_update_input(
            "mimo",
            Some("tp-xxxxx"),
            MIMO_PAYG_BASE_URL,
            Some(MIMO_PAYG_ANTHROPIC_URL),
            r#"["openai_chat_completions"]"#,
            None,
            &mut input,
        );
        assert_eq!(
            input.protocol.as_deref(),
            Some(r#"["openai_chat_completions","anthropic_messages"]"#)
        );
    }

    #[test]
    fn deepseek_uses_official_v4_models_and_anthropic_endpoint() {
        let mut input = CreateProviderInput {
            requires_api_key: None,
            name: "DeepSeek".into(),
            provider_type: "deepseek".into(),
            base_url: DEEPSEEK_BASE_URL.into(),
            api_key: Some("sk-test".into()),
            default_model: "deepseek-flash".into(),
            reasoning_model: None,
            supported_models: None,
            model_mapping: None,
            extra_headers: None,
            anthropic_base_url: None,
            responses_base_url: None,
            protocol: "openai_chat_completions".into(),
            timeout_seconds: Some(120),
            auto_cache_control: None,
            model_capabilities: None,
            provider_quirks: None,
            body_filter_enabled: None,
            thinking_rectifier_enabled: None,
            error_mapper_enabled: None,
            model_degradation_chain: None,
            model_context_windows: None,
            enabled: Some(true),
        };
        apply_to_create_input(&mut input);
        assert_eq!(
            input.anthropic_base_url.as_deref(),
            Some(DEEPSEEK_ANTHROPIC_URL)
        );
        assert_eq!(input.reasoning_model.as_deref(), Some("deepseek-v4-pro"));
        assert_eq!(
            input.supported_models.as_deref(),
            Some(DEEPSEEK_SUPPORTED_MODELS)
        );
        assert_eq!(
            input.protocol,
            r#"["openai_chat_completions","anthropic_messages","openai_responses"]"#
        );
        assert_eq!(input.responses_base_url.as_deref(), Some(DEEPSEEK_BASE_URL));
    }

    #[test]
    fn deepseek_preserves_custom_proxy_urls() {
        let mut input = CreateProviderInput {
            requires_api_key: None,
            name: "DeepSeek Proxy".into(),
            provider_type: "deepseek".into(),
            base_url: "https://proxy.example.com/v1".into(),
            api_key: Some("sk-test".into()),
            default_model: "deepseek-flash".into(),
            reasoning_model: Some("deepseek-v4-pro".into()),
            supported_models: Some(r#"["custom-deepseek"]"#.into()),
            model_mapping: None,
            extra_headers: None,
            anthropic_base_url: Some("https://proxy.example.com/anthropic".into()),
            responses_base_url: None,
            protocol: r#"["openai_chat_completions"]"#.into(),
            timeout_seconds: Some(120),
            auto_cache_control: None,
            model_capabilities: None,
            provider_quirks: None,
            body_filter_enabled: None,
            thinking_rectifier_enabled: None,
            error_mapper_enabled: None,
            model_degradation_chain: None,
            model_context_windows: None,
            enabled: Some(true),
        };
        apply_to_create_input(&mut input);
        assert_eq!(input.base_url, "https://proxy.example.com/v1");
        assert_eq!(
            input.anthropic_base_url.as_deref(),
            Some("https://proxy.example.com/anthropic")
        );
        assert_eq!(
            input.supported_models.as_deref(),
            Some(r#"["custom-deepseek"]"#)
        );
        // 自定义代理不注入官方 Responses 端点,否则会绕过代理直连 DeepSeek
        assert_eq!(input.responses_base_url.as_deref(), None);
        assert!(!input.protocol.contains("openai_responses"));
    }

    fn deepseek_create_input() -> CreateProviderInput {
        CreateProviderInput {
            requires_api_key: None,
            name: "DeepSeek".into(),
            provider_type: "deepseek".into(),
            base_url: DEEPSEEK_BASE_URL.into(),
            api_key: Some("sk-test".into()),
            default_model: "deepseek-flash".into(),
            reasoning_model: None,
            supported_models: None,
            model_mapping: None,
            extra_headers: None,
            anthropic_base_url: None,
            responses_base_url: None,
            protocol: "openai_chat_completions".into(),
            timeout_seconds: Some(120),
            auto_cache_control: None,
            model_capabilities: None,
            provider_quirks: None,
            body_filter_enabled: None,
            thinking_rectifier_enabled: None,
            error_mapper_enabled: None,
            model_degradation_chain: None,
            model_context_windows: None,
            enabled: Some(true),
        }
    }

    // DeepSeek 的官方端点原生支持 Responses API；创建时自动补齐，用户无需手填。
    #[test]
    fn deepseek_custom_base_url_does_not_inject_official_endpoints_or_models() {
        let mut input = deepseek_create_input();
        input.base_url = "https://maas-api.cn-huabei-1.xf-yun.com/v2".into();
        input.default_model = "xopdeepseek41flash1017".into();
        apply_to_create_input(&mut input);
        assert_eq!(input.base_url, "https://maas-api.cn-huabei-1.xf-yun.com/v2");
        assert_eq!(input.anthropic_base_url, None);
        assert_eq!(input.responses_base_url, None);
        assert_eq!(input.reasoning_model, None);
        assert_eq!(input.supported_models, None);
        assert!(!input.protocol.contains("openai_responses"));
    }

    #[test]
    fn deepseek_create_adds_native_responses_endpoint() {
        let mut input = deepseek_create_input();
        apply_to_create_input(&mut input);
        assert_eq!(input.responses_base_url.as_deref(), Some(DEEPSEEK_BASE_URL));
        assert!(input.protocol.contains("openai_responses"));
    }

    #[test]
    fn deepseek_create_preserves_custom_responses_endpoint() {
        let mut input = deepseek_create_input();
        input.responses_base_url = Some("https://proxy.example.com/responses".into());
        apply_to_create_input(&mut input);
        assert_eq!(
            input.responses_base_url.as_deref(),
            Some("https://proxy.example.com/responses")
        );
    }

    #[test]
    fn deepseek_update_does_not_force_responses_on_unchanged_provider() {
        let mut input = UpdateProviderInput::default();
        apply_to_update_input(
            "deepseek",
            Some("sk-test"),
            DEEPSEEK_BASE_URL,
            Some(DEEPSEEK_ANTHROPIC_URL),
            r#"["openai_chat_completions","anthropic_messages"]"#,
            None,
            &mut input,
        );
        // 更新不再无条件补回：已有用户关闭后下次保存不会被悄悄打开。
        assert_eq!(input.responses_base_url, None);
        assert_eq!(
            input.protocol.as_deref(),
            Some(r#"["openai_chat_completions","anthropic_messages"]"#)
        );
    }

    #[test]
    fn deepseek_update_respects_explicit_clear_and_unchecked_responses() {
        let mut input = UpdateProviderInput {
            responses_base_url: Some(String::new()),
            protocol: Some(r#"["openai_chat_completions","anthropic_messages"]"#.into()),
            ..Default::default()
        };
        apply_to_update_input(
            "deepseek",
            Some("sk-test"),
            DEEPSEEK_BASE_URL,
            Some(DEEPSEEK_ANTHROPIC_URL),
            r#"["openai_chat_completions","anthropic_messages","openai_responses"]"#,
            Some(DEEPSEEK_BASE_URL),
            &mut input,
        );
        assert_eq!(input.responses_base_url.as_deref(), Some(""));
        assert!(!input
            .protocol
            .as_deref()
            .unwrap()
            .contains("openai_responses"));
    }

    #[test]
    fn deepseek_update_custom_base_clears_stale_official_endpoints() {
        let mut input = UpdateProviderInput {
            base_url: Some("https://proxy.example.com/v1".into()),
            protocol: Some(
                r#"["openai_chat_completions","anthropic_messages","openai_responses"]"#.into(),
            ),
            ..Default::default()
        };
        apply_to_update_input(
            "deepseek",
            Some("sk-proxy"),
            DEEPSEEK_BASE_URL,
            Some(DEEPSEEK_ANTHROPIC_URL),
            r#"["openai_chat_completions","anthropic_messages","openai_responses"]"#,
            Some(DEEPSEEK_BASE_URL),
            &mut input,
        );
        assert_eq!(
            input.base_url.as_deref(),
            Some("https://proxy.example.com/v1")
        );
        assert_eq!(input.responses_base_url.as_deref(), Some(""));
        assert_eq!(input.anthropic_base_url.as_deref(), Some(""));
        assert!(!input
            .protocol
            .as_deref()
            .unwrap()
            .contains("openai_responses"));
    }

    #[test]
    fn deepseek_update_preserves_custom_responses_endpoint() {
        let mut input = UpdateProviderInput {
            responses_base_url: Some("https://proxy.example.com/responses".into()),
            ..Default::default()
        };
        apply_to_update_input(
            "deepseek",
            Some("sk-test"),
            DEEPSEEK_BASE_URL,
            Some(DEEPSEEK_ANTHROPIC_URL),
            r#"["openai_chat_completions","anthropic_messages"]"#,
            None,
            &mut input,
        );
        assert_eq!(
            input.responses_base_url.as_deref(),
            Some("https://proxy.example.com/responses")
        );
    }
}
