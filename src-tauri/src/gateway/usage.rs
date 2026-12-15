//! 从上游响应里提取 (input_tokens, output_tokens)。
//!
//! 三种上游协议的 usage 字段形态不同,这里收敛为单一来源,供各协议 handler 共用,
//! 避免在 routes.rs 里散落多份字段映射、改一处漏一处。

use serde_json::Value;

use crate::storage::pricing::{calculate_cost_with_cache, ModelPrice};

/// 一次请求的 token 计数。把原先 `log_request_success` 尾部 4 个相邻
/// `Option<i64>`(input/output/cache_write/cache_read)收敛成具名字段,
/// 消除"传参写反顺序"这一类隐患——4 个同型 `Option<i64>` 排在一起最易出错。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TokenUsage {
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub cache_write: Option<i64>,
    pub cache_read: Option<i64>,
    /// `input` 是否已包含 `cache_read`,由产出这组 usage 的上游协议决定。
    pub input_semantics: InputCacheSemantics,
}

/// 上游 usage 里 input 与缓存 token 的包含关系。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InputCacheSemantics {
    /// OpenAI Chat / Responses(`prompt_tokens`/`input_tokens` 含 `cached_tokens`)、
    /// Gemini(`promptTokenCount` 含 `cachedContentTokenCount`)。
    /// 设为默认值:没有显式缓存价时计费结果与引入本字段前完全一致(整段 input 按原价)。
    #[default]
    IncludesCacheRead,
    /// Anthropic Messages:`input_tokens` 不含 `cache_read_input_tokens` /
    /// `cache_creation_input_tokens`,缓存 token 需另行计费。
    ExcludesCache,
}

impl TokenUsage {
    pub fn from_optional(usage: Option<&Value>, input_semantics: InputCacheSemantics) -> Self {
        usage
            .map(|u| Self::from_json(u, input_semantics))
            .unwrap_or(Self {
                input_semantics,
                ..Default::default()
            })
    }

    /// 从上游 usage 对象读取。字段缺失保持 None(未知),不当成 0。
    pub fn from_json(usage: &Value, input_semantics: InputCacheSemantics) -> Self {
        let (cache_write, cache_read) = crate::storage::request_logs::extract_cache_tokens(usage);
        Self {
            input: read_first(Some(usage), &["prompt_tokens", "input_tokens"]),
            output: read_first(Some(usage), &["completion_tokens", "output_tokens"]),
            cache_write,
            cache_read,
            input_semantics,
        }
    }

    /// 按上游口径计算成本(USD)。`input` 原值不变,只影响 cost。
    ///
    /// - `ExcludesCache`(Anthropic):input + output + cache_read + cache_write 分别计费,
    ///   未配缓存价时按 Anthropic 默认倍率(读 ×0.1、写 ×1.25)。
    /// - `IncludesCacheRead`(OpenAI / Gemini):cached 已在 input 里,不能再加一遍。
    ///   只有该模型配了**显式** cache_read 价才拆成 (input − cache_read) 原价 +
    ///   cache_read 缓存价;没配就整段 input 按原价。原因:默认 0.1 倍率是 Anthropic 的,
    ///   OpenAI 的折扣是 0.5 / 0.25 / 0.1 不等,拿错倍率会低报 OpenAI 成本,宁可按原价高报。
    ///   这类协议没有 cache_write 概念,不计。
    pub fn cost(&self, price: &ModelPrice) -> f64 {
        match self.input_semantics {
            InputCacheSemantics::ExcludesCache => calculate_cost_with_cache(
                self.input,
                self.output,
                self.cache_read,
                self.cache_write,
                price,
            ),
            InputCacheSemantics::IncludesCacheRead => match (price.cache_read, self.cache_read) {
                (Some(_), Some(cache_read)) => {
                    let uncached = (self.input.unwrap_or(0) - cache_read).max(0);
                    calculate_cost_with_cache(
                        Some(uncached),
                        self.output,
                        Some(cache_read),
                        None,
                        price,
                    )
                }
                _ => calculate_cost_with_cache(self.input, self.output, None, None, price),
            },
        }
    }
}

/// 算出这次请求的成本,并把计价依据写进日志附加信息。
///
/// 知道供应商实例就按实例计价(同名供应商不会串价),否则按名称。没有可用价格,或按 token
/// 计价却没有用量时返回 None,界面显示「未定价」,不当成 0。按次计价的只要成功就收费。
pub fn charge_request(
    conn: &rusqlite::Connection,
    provider_name: &str,
    model: &str,
    usage: &TokenUsage,
    status_code: i64,
    meta: &mut crate::storage::request_logs::LogMeta,
) -> Option<f64> {
    use crate::storage::pricing::{basis_json, load_price_table, PriceOwner};

    let has_usage = usage.input.is_some() || usage.output.is_some();
    if !has_usage && !(200..300).contains(&status_code) {
        return None;
    }
    meta.input_excludes_cache =
        has_usage.then_some(usage.input_semantics == InputCacheSemantics::ExcludesCache);
    let owner = match meta.provider_id.as_deref() {
        Some(id) => PriceOwner::Instance(id),
        None => PriceOwner::Label(provider_name),
    };
    let priced = load_price_table(conn).and_then(|table| {
        table
            .cost_with_basis(owner, model, usage)
            .map(|(cost, basis)| Ok((cost, basis_json(&basis)?)))
            .transpose()
    });
    match priced {
        Ok(Some((cost, basis))) => {
            meta.cost_basis = Some(basis);
            Some(cost)
        }
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(provider_name, model, error = %e, "price lookup failed; cost left empty");
            None
        }
    }
}

/// 按一组候选 key 从 usage 对象里读第一个命中的 i64。
fn read_first(usage: Option<&Value>, keys: &[&str]) -> Option<i64> {
    let usage = usage?;
    keys.iter()
        .find_map(|k| usage.get(*k).and_then(|v| v.as_i64()))
}

/// OpenAI Chat / Responses 形态:`usage.{prompt_tokens|input_tokens}` /
/// `usage.{completion_tokens|output_tokens}`。兼容两套字段名。
pub fn extract_chat(upstream: &Value) -> (Option<i64>, Option<i64>) {
    let usage = upstream.get("usage");
    let input = read_first(usage, &["prompt_tokens", "input_tokens"]);
    let output = read_first(usage, &["completion_tokens", "output_tokens"]);
    (input, output)
}

/// Anthropic Messages 形态:`usage.input_tokens` / `usage.output_tokens`。
pub fn extract_anthropic(upstream: &Value) -> (Option<i64>, Option<i64>) {
    let usage = upstream.get("usage");
    let input = read_first(usage, &["input_tokens"]);
    let output = read_first(usage, &["output_tokens"]);
    (input, output)
}

/// Gemini 形态的 `usageMetadata`。思考部分(`thoughtsTokenCount`)不在
/// `candidatesTokenCount` 里但同样按输出计费,要加上。
pub fn from_gemini(metadata: Option<&Value>) -> TokenUsage {
    let candidates = read_first(metadata, &["candidatesTokenCount"]);
    let thoughts = read_first(metadata, &["thoughtsTokenCount"]);
    TokenUsage {
        input: read_first(metadata, &["promptTokenCount"]),
        output: match (candidates, thoughts) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
        },
        cache_write: None,
        cache_read: metadata.and_then(|m| crate::storage::request_logs::extract_cache_tokens(m).1),
        input_semantics: InputCacheSemantics::IncludesCacheRead,
    }
}

/// Gemini 流式 SSE 里最后一个带 `usageMetadata` 的 JSON chunk（通常在末尾）。
pub fn extract_gemini_stream_usage(sse_text: &str) -> TokenUsage {
    let mut last: Option<Value> = None;
    for line in sse_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let data = trimmed
            .strip_prefix("data:")
            .map(str::trim)
            .unwrap_or(trimmed);
        if let Ok(v) = serde_json::from_str::<Value>(data) {
            if v.get("usageMetadata").is_some() {
                last = Some(v);
            }
        }
    }
    from_gemini(last.as_ref().and_then(|v| v.get("usageMetadata")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_reads_prompt_completion_tokens() {
        let v = json!({"usage": {"prompt_tokens": 12, "completion_tokens": 34}});
        assert_eq!(extract_chat(&v), (Some(12), Some(34)));
    }

    #[test]
    fn chat_falls_back_to_input_output_tokens() {
        let v = json!({"usage": {"input_tokens": 5, "output_tokens": 7}});
        assert_eq!(extract_chat(&v), (Some(5), Some(7)));
    }

    #[test]
    fn anthropic_reads_input_output_tokens() {
        let v = json!({"usage": {"input_tokens": 100, "output_tokens": 200}});
        assert_eq!(extract_anthropic(&v), (Some(100), Some(200)));
    }

    #[test]
    fn gemini_stream_usage_reads_last_usage_metadata() {
        let sse = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"hi\"}]}}]}\n\n",
            "data: {\"usageMetadata\":{\"promptTokenCount\":12,\"candidatesTokenCount\":5}}\n\n"
        );
        let usage = extract_gemini_stream_usage(sse);
        assert_eq!((usage.input, usage.output), (Some(12), Some(5)));
        let none = extract_gemini_stream_usage("data: {}\n\n");
        assert_eq!((none.input, none.output), (None, None));
    }

    #[test]
    fn gemini_reads_usage_metadata() {
        let v = json!({"promptTokenCount": 9, "candidatesTokenCount": 11,
            "thoughtsTokenCount": 4, "cachedContentTokenCount": 6});
        let usage = from_gemini(Some(&v));
        assert_eq!((usage.input, usage.output), (Some(9), Some(15)));
        assert_eq!(usage.cache_read, Some(6));
    }

    fn price(cache_read: Option<f64>, cache_write: Option<f64>) -> ModelPrice {
        ModelPrice {
            input: 2.0,
            output: 8.0,
            cache_read,
            cache_write,
        }
    }

    fn usage(semantics: InputCacheSemantics) -> TokenUsage {
        TokenUsage {
            input: Some(10_000),
            output: Some(100),
            cache_write: Some(2_000),
            cache_read: Some(8_000),
            input_semantics: semantics,
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-12, "{actual} != {expected}");
    }

    #[test]
    fn cost_excludes_cache_bills_cache_tokens_with_default_multipliers() {
        // 10000×2 + 100×8 + 8000×(2×0.1) + 2000×(2×1.25)
        let cost = usage(InputCacheSemantics::ExcludesCache).cost(&price(None, None));
        assert_close(cost, (20_000.0 + 800.0 + 1_600.0 + 5_000.0) / 1e6);
    }

    #[test]
    fn cost_excludes_cache_prefers_explicit_cache_prices() {
        // 10000×2 + 100×8 + 8000×0.3 + 2000×4
        let cost = usage(InputCacheSemantics::ExcludesCache).cost(&price(Some(0.3), Some(4.0)));
        assert_close(cost, (20_000.0 + 800.0 + 2_400.0 + 8_000.0) / 1e6);
    }

    #[test]
    fn cost_includes_cache_read_without_explicit_price_keeps_full_input_price() {
        // 无显式缓存价:cached 不打折,也不重复计;cache_write 不计。
        let cost = usage(InputCacheSemantics::IncludesCacheRead).cost(&price(None, None));
        assert_close(cost, (20_000.0 + 800.0) / 1e6);
    }

    #[test]
    fn cost_includes_cache_read_with_explicit_price_discounts_cached_part() {
        // (10000-8000)×2 + 8000×0.5 + 100×8;cache_write 不计。
        let cost = usage(InputCacheSemantics::IncludesCacheRead).cost(&price(Some(0.5), Some(9.0)));
        assert_close(cost, (4_000.0 + 4_000.0 + 800.0) / 1e6);
    }

    #[test]
    fn cost_includes_cache_read_floors_uncached_input_at_zero() {
        let u = TokenUsage {
            input: Some(100),
            output: None,
            cache_write: None,
            cache_read: Some(500),
            input_semantics: InputCacheSemantics::IncludesCacheRead,
        };
        assert_close(u.cost(&price(Some(0.5), None)), 500.0 * 0.5 / 1e6);
    }

    #[test]
    fn default_semantics_is_includes_cache_read() {
        assert_eq!(
            TokenUsage::default().input_semantics,
            InputCacheSemantics::IncludesCacheRead
        );
    }

    #[test]
    fn missing_usage_yields_none() {
        let v = json!({});
        assert_eq!(extract_chat(&v), (None, None));
        assert_eq!(extract_anthropic(&v), (None, None));
        let gemini = from_gemini(v.get("usageMetadata"));
        assert_eq!((gemini.input, gemini.output), (None, None));
    }
}
