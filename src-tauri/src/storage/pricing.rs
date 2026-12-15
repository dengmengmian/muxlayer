use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::errors::AppError;
use crate::gateway::usage::{InputCacheSemantics, TokenUsage};
use crate::storage::generated_provider_catalog as catalog;

/// 计价单位。一个供应商的一个模型同一时间只有一种计价方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PriceUnit {
    #[serde(rename = "usd_per_1m_tokens")]
    UsdPer1mTokens,
    UsdPerRequest,
}

impl PriceUnit {
    fn as_str(self) -> &'static str {
        match self {
            PriceUnit::UsdPer1mTokens => "usd_per_1m_tokens",
            PriceUnit::UsdPerRequest => "usd_per_request",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "usd_per_1m_tokens" => Some(PriceUnit::UsdPer1mTokens),
            "usd_per_request" => Some(PriceUnit::UsdPerRequest),
            _ => None,
        }
    }
}

/// 一条自定义价格记录。改价会新增一条并结束上一条,从不改写旧记录。
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct PriceRecord {
    pub id: String,
    /// null = 没有对应的已配置供应商(例如从客户端日志同步来的官方账号用量)。
    pub provider_id: Option<String>,
    /// 定价时供应商的名字。
    pub provider_name: String,
    /// 模型 ID,或 `*` 表示该供应商的所有模型。
    pub model_pattern: String,
    pub unit: PriceUnit,
    pub input_price: Option<f64>,
    pub output_price: Option<f64>,
    pub cache_read_price: Option<f64>,
    pub cache_write_price: Option<f64>,
    pub request_price: Option<f64>,
    pub effective_from: String,
    /// null = 仍在生效。
    pub effective_until: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct SetModelPriceInput {
    pub provider_id: String,
    pub model_pattern: String,
    pub unit: PriceUnit,
    /// 按 token 计价时必填。
    pub input_price: Option<f64>,
    pub output_price: Option<f64>,
    /// 缺省时按默认倍率推算。
    pub cache_read_price: Option<f64>,
    pub cache_write_price: Option<f64>,
    /// 按次计价时必填。
    pub request_price: Option<f64>,
    /// RFC 3339。缺省为现在;不能晚于现在,也不能早于上一条记录的生效时间。
    pub effective_from: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PriceSource {
    /// 用户为这个供应商设的价格。
    Custom,
    /// 内置默认价,供应商类型一致。
    Builtin,
    /// 内置默认价,来自其他类型的同名模型(例如中转站转卖)。
    BuiltinOtherProvider,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CostRecordedBy {
    /// 请求发生时计算。
    Realtime,
    /// 事后按当时的价目估算。
    Backfill,
}

/// 一条请求成本的计价依据,序列化后存进 `request_logs.cost_basis`。
/// 记录后不随改价变化。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct CostBasis {
    pub recorded_by: CostRecordedBy,
    pub source: PriceSource,
    pub price_id: String,
    /// 价格归属的供应商名字(自定义价)或类型(内置价)。
    pub price_provider: String,
    pub model: String,
    pub model_pattern: String,
    pub unit: PriceUnit,
    /// 实际用于计算的单价。
    pub input_price: Option<f64>,
    pub output_price: Option<f64>,
    pub cache_read_price: Option<f64>,
    pub cache_write_price: Option<f64>,
    pub request_price: Option<f64>,
    /// 这条价格的生效时间;内置价为本机开始使用它的时间。
    pub effective_from: Option<String>,
    /// 请求发生时还没有任何可用价格,用的是之后才有的价格。
    pub retroactive: bool,
    pub calculated_at: String,
}

/// 查价时怎么指明供应商。
#[derive(Debug, Clone, Copy)]
pub enum PriceOwner<'a> {
    Instance(&'a str),
    /// 日志里记录的名字。历史日志没有供应商 ID,只能按名字对应。
    Label(&'a str),
}

/// 价格列表的一行:内置默认价,或某个供应商当前生效的自定义价(按 token 计)。
/// 按次计价和历史记录见 [`PriceRecord`]。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ModelPricing {
    pub id: String,
    /// 内置价是供应商类型;自定义价是供应商名字。
    pub provider: String,
    /// 自定义价所属的供应商;内置价为 null。
    pub provider_id: Option<String>,
    pub model_pattern: String,
    pub input_price: f64,  // $/1M input tokens
    pub output_price: f64, // $/1M output tokens
    pub is_custom: bool,
    pub updated_at: String,
}

/// Ensure the model_pricing table has default entries. Returns how many default
/// rows were newly inserted (INSERT OR IGNORE, idempotent).
pub fn ensure_defaults(conn: &Connection) -> Result<usize, AppError> {
    let now = chrono::Utc::now().to_rfc3339();
    let mut inserted = 0;
    for (provider, model, input_price, output_price) in catalog::MODEL_PRICING_DEFAULTS {
        inserted += insert_default(conn, &now, provider, model, *input_price, *output_price)?;
    }
    Ok(inserted)
}

fn insert_default(
    conn: &Connection,
    now: &str,
    provider: &str,
    model: &str,
    input_price: f64,
    output_price: f64,
) -> Result<usize, AppError> {
    let id = format!("default_{provider}_{model}");
    let n = conn.execute(
        "INSERT OR IGNORE INTO model_pricing (id, provider, model_pattern, input_price, output_price, is_custom, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
        params![&id, provider, model, input_price, output_price, now],
    )?;
    Ok(n)
}

/// 未配置缓存价时的默认倍率(Anthropic 定价口径):
/// 读缓存 = input × 0.1,写缓存(5 分钟 TTL)= input × 1.25。
pub const DEFAULT_CACHE_READ_MULTIPLIER: f64 = 0.1;
pub const DEFAULT_CACHE_WRITE_MULTIPLIER: f64 = 1.25;

/// 一个模型的单价($/1M tokens)。cache_* 为 None 表示未配置,计费时按默认倍率推算。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
}

impl ModelPrice {
    pub fn cache_read_price(&self) -> f64 {
        self.cache_read
            .unwrap_or(self.input * DEFAULT_CACHE_READ_MULTIPLIER)
    }

    pub fn cache_write_price(&self) -> f64 {
        self.cache_write
            .unwrap_or(self.input * DEFAULT_CACHE_WRITE_MULTIPLIER)
    }
}

/// 价格表的一行(匹配用)。
#[derive(Debug, Clone)]
pub struct PriceRow {
    id: String,
    provider_id: Option<String>,
    provider: String,
    model_pattern: String,
    is_custom: bool,
    /// 旧自定义价,填的供应商文字对不上任何供应商。沿用旧版规则:按模型名对所有供应商生效。
    applies_to_any_provider: bool,
    unit: PriceUnit,
    price: ModelPrice,
    request_price: f64,
    effective_from: Option<String>,
    effective_until: Option<String>,
}

#[cfg(test)]
impl PriceRow {
    fn test(provider: &str, model: &str, is_custom: bool, input: f64, output: f64) -> Self {
        Self {
            id: format!("{provider}_{model}"),
            provider_id: None,
            provider: provider.to_string(),
            model_pattern: model.to_string(),
            is_custom,
            applies_to_any_provider: false,
            unit: PriceUnit::UsdPer1mTokens,
            price: ModelPrice {
                input,
                output,
                cache_read: None,
                cache_write: None,
            },
            request_price: 0.0,
            effective_from: None,
            effective_until: None,
        }
    }
}

impl PriceRow {
    fn belongs_to(&self, label: &str) -> bool {
        self.provider.eq_ignore_ascii_case(label)
    }

    /// 时间缺失或无法解析的旧数据视为一直有效。
    fn started_by(&self, at: DateTime<Utc>) -> bool {
        parse_time(self.effective_from.as_deref()).is_none_or(|from| from <= at)
    }

    fn effective_at(&self, at: DateTime<Utc>) -> bool {
        self.started_by(at) && parse_time(self.effective_until.as_deref()).is_none_or(|t| at < t)
    }

    fn same_price(&self, other: &Self) -> bool {
        self.unit == other.unit
            && self.price == other.price
            && self.request_price == other.request_price
    }
}

fn parse_time(raw: Option<&str>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw?)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

#[derive(Debug, Clone)]
struct Instance {
    id: String,
    name: String,
    provider_type: String,
}

/// 查到的价格及命中方式。
struct PriceMatch<'a> {
    row: &'a PriceRow,
    source: PriceSource,
    retroactive: bool,
}

/// 一次性加载的价格表,按与 `get_price` 相同的规则在内存里匹配,
/// 供批量场景(成本聚合、会话同步、回填)避免每行查库。
#[derive(Debug, Clone, Default)]
pub struct PriceTable {
    rows: Vec<PriceRow>,
    instances: Vec<Instance>,
}

/// 客户端日志同步用的固定标签,对应价格表里的供应商类型。
fn type_of_session_label(label: &str) -> Option<&'static str> {
    match label {
        "anthropic_official" => Some("anthropic"),
        "openai_official" => Some("openai"),
        "google_official" => Some("google_gemini"),
        _ => None,
    }
}

impl PriceTable {
    pub fn from_rows(rows: Vec<PriceRow>) -> Self {
        Self {
            rows,
            instances: Vec::new(),
        }
    }

    /// 当前按 token 计的单价。按次计价的模型返回 None。
    ///
    /// 自定义价只用这个供应商自己的;没有时才用内置默认价(先同类型,再按模型名跨类型)。
    pub fn lookup(&self, provider: &str, model: &str) -> Option<ModelPrice> {
        self.resolve(PriceOwner::Label(provider), model, Utc::now(), false)
            .filter(|m| m.row.unit == PriceUnit::UsdPer1mTokens)
            .map(|m| m.row.price)
    }

    /// 现在这一次请求的成本和计价依据。没有可用价格返回 None。
    pub fn cost_with_basis(
        &self,
        owner: PriceOwner,
        model: &str,
        usage: &TokenUsage,
    ) -> Option<(f64, CostBasis)> {
        let found = self.resolve(owner, model, Utc::now(), false)?;
        found.charge(model, usage, CostRecordedBy::Realtime)
    }

    fn resolve(
        &self,
        owner: PriceOwner,
        model: &str,
        at: DateTime<Utc>,
        allow_later_price: bool,
    ) -> Option<PriceMatch<'_>> {
        let find = |instance: &Instance| {
            self.find_custom(model, at, allow_later_price, |row| {
                row.provider_id.as_deref() == Some(&instance.id)
            })
            .or_else(|| {
                self.find_custom(model, at, allow_later_price, |row| {
                    row.applies_to_any_provider
                })
            })
            .or_else(|| self.find_builtin(&instance.provider_type, model, at))
        };
        match owner {
            PriceOwner::Instance(id) => self.instances.iter().find(|i| i.id == id).and_then(find),
            PriceOwner::Label(label) => {
                let matches: Vec<_> = self
                    .instances
                    .iter()
                    .filter(|i| i.name.eq_ignore_ascii_case(label))
                    .map(find)
                    .collect();
                if matches.is_empty() {
                    return self.resolve_unconfigured(label, model, at, allow_later_price);
                }
                agreed(matches)
            }
        }
    }

    /// 给已经记下的请求找价格。记了供应商编号就认编号:改名、重名都不会串价。
    fn resolve_logged(
        &self,
        provider_id: Option<&str>,
        label: &str,
        model: &str,
        at: DateTime<Utc>,
    ) -> Option<PriceMatch<'_>> {
        let Some(id) = provider_id else {
            return self.resolve(PriceOwner::Label(label), model, at, true);
        };
        if self.instances.iter().any(|i| i.id == id) {
            return self.resolve(PriceOwner::Instance(id), model, at, true);
        }
        // 供应商已经删掉:先用它自己留下的价格。名字现在归别人时不再按名字猜。
        self.find_custom(model, at, true, |row| {
            row.provider_id.as_deref() == Some(id)
        })
        .or_else(|| {
            let is_reused = self
                .instances
                .iter()
                .any(|i| i.name.eq_ignore_ascii_case(label));
            (!is_reused)
                .then(|| self.resolve_unconfigured(label, model, at, true))
                .flatten()
        })
    }

    /// 名字对不上任何现有供应商:已删除的供应商、客户端日志同步的标签。
    fn resolve_unconfigured(
        &self,
        label: &str,
        model: &str,
        at: DateTime<Utc>,
        allow_later_price: bool,
    ) -> Option<PriceMatch<'_>> {
        let type_name = type_of_session_label(label).unwrap_or(label);
        let mut owners: Vec<Option<&str>> = self
            .rows
            .iter()
            .filter(|r| r.is_custom && r.provider_id.is_some() && r.belongs_to(label))
            .map(|r| r.provider_id.as_deref())
            .collect();
        owners.sort();
        owners.dedup();
        owners.push(None);
        let customs: Vec<_> = owners
            .into_iter()
            .filter_map(|id| {
                self.find_custom(model, at, allow_later_price, |row| {
                    row.provider_id.as_deref() == id
                        && (row.belongs_to(label) || (id.is_none() && row.belongs_to(type_name)))
                })
            })
            .map(Some)
            .collect();
        if !customs.is_empty() {
            return agreed(customs);
        }
        self.find_builtin(type_name, model, at)
    }

    fn find_custom(
        &self,
        model: &str,
        at: DateTime<Utc>,
        allow_later_price: bool,
        owned: impl Fn(&PriceRow) -> bool,
    ) -> Option<PriceMatch<'_>> {
        let mut patterns = model_candidates(model);
        patterns.push("*");
        let of_pattern = |pattern: &str| {
            self.rows
                .iter()
                .filter(|r| r.is_custom && owned(r) && r.model_pattern == pattern)
                .collect::<Vec<_>>()
        };
        let start = |r: &&PriceRow| parse_time(r.effective_from.as_deref());
        let effective = patterns.iter().find_map(|pattern| {
            of_pattern(pattern)
                .into_iter()
                .filter(|r| r.effective_at(at))
                .max_by_key(start)
        });
        if let Some(row) = effective {
            return Some(PriceMatch {
                row,
                source: PriceSource::Custom,
                retroactive: false,
            });
        }
        if !allow_later_price {
            return None;
        }
        patterns
            .iter()
            .find_map(|pattern| {
                of_pattern(pattern)
                    .into_iter()
                    .filter(|r| !r.started_by(at))
                    .min_by_key(start)
            })
            .map(|row| PriceMatch {
                row,
                source: PriceSource::Custom,
                retroactive: true,
            })
    }

    fn find_builtin(
        &self,
        provider_type: &str,
        model: &str,
        at: DateTime<Utc>,
    ) -> Option<PriceMatch<'_>> {
        let builtin = || self.rows.iter().filter(|r| !r.is_custom);
        let matched = |row, source| PriceMatch {
            row,
            source,
            retroactive: !PriceRow::started_by(row, at),
        };
        let same_type = [model, strip_model_qualifier(model), "*"]
            .into_iter()
            .find_map(|pattern| {
                builtin().find(|r| r.belongs_to(provider_type) && r.model_pattern == pattern)
            });
        if let Some(row) = same_type {
            return Some(matched(row, PriceSource::Builtin));
        }
        // 中转站等供应商的类型和价格表对不上,但模型名通常全局唯一,按模型名兜底。
        model_candidates(model)
            .into_iter()
            .find_map(|pattern| builtin().find(|r| r.model_pattern == pattern))
            .map(|row| matched(row, PriceSource::BuiltinOtherProvider))
    }
}

/// 同名的多个供应商价格不一致时无法判断该用哪个,宁可没有成本也不猜。
fn agreed<'a>(matches: Vec<Option<PriceMatch<'a>>>) -> Option<PriceMatch<'a>> {
    let mut all = matches.into_iter().collect::<Option<Vec<_>>>()?;
    let first = all.pop()?;
    all.iter()
        .all(|m| m.row.same_price(first.row))
        .then_some(first)
}

/// 原 model、去掉 `[qualifier]` 的 base,以及各自去掉 "vendor/" 前缀的形式
/// ("z-ai/glm-5" → "glm-5",应对 OpenRouter 风格的 model id)。
fn model_candidates(model: &str) -> Vec<&str> {
    let base = strip_model_qualifier(model);
    let mut candidates = vec![model, base];
    for name in [model, base] {
        if let Some((_, after)) = name.rsplit_once('/') {
            candidates.push(after);
        }
    }
    candidates
}

impl PriceMatch<'_> {
    fn charge(
        &self,
        model: &str,
        usage: &TokenUsage,
        recorded_by: CostRecordedBy,
    ) -> Option<(f64, CostBasis)> {
        let row = self.row;
        let per_token = row.unit == PriceUnit::UsdPer1mTokens;
        if per_token && usage.input.is_none() && usage.output.is_none() {
            return None;
        }
        let cost = if per_token {
            usage.cost(&row.price)
        } else {
            row.request_price
        };
        let (cache_read, cache_write) = match usage.input_semantics {
            InputCacheSemantics::ExcludesCache => (
                row.price.cache_read_price(),
                Some(row.price.cache_write_price()),
            ),
            // 与 TokenUsage::cost 一致:没配缓存价时缓存命中按原价算。
            InputCacheSemantics::IncludesCacheRead => {
                (row.price.cache_read.unwrap_or(row.price.input), None)
            }
        };
        let basis = CostBasis {
            recorded_by,
            source: self.source,
            price_id: row.id.clone(),
            price_provider: row.provider.clone(),
            model: model.to_string(),
            model_pattern: row.model_pattern.clone(),
            unit: row.unit,
            input_price: per_token.then_some(row.price.input),
            output_price: per_token.then_some(row.price.output),
            cache_read_price: per_token.then_some(cache_read),
            cache_write_price: cache_write.filter(|_| per_token),
            request_price: (!per_token).then_some(row.request_price),
            effective_from: row.effective_from.clone(),
            retroactive: self.retroactive,
            calculated_at: Utc::now().to_rfc3339(),
        };
        Some((cost, basis))
    }
}

/// 一次请求的成本与计价依据(JSON,直接写入 `request_logs.cost_basis`)。
/// 在请求完成时调用;没有可用价格返回 None。
pub fn cost_with_basis(
    conn: &Connection,
    provider_id: &str,
    model: &str,
    usage: &TokenUsage,
) -> Result<Option<(f64, String)>, AppError> {
    load_price_table(conn)?
        .cost_with_basis(PriceOwner::Instance(provider_id), model, usage)
        .map(|(cost, basis)| Ok((cost, basis_json(&basis)?)))
        .transpose()
}

/// 某个供应商的某个模型现在按什么价计费。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct EffectivePrice {
    pub model: String,
    /// 与真实请求用同一套匹配规则算出;null = 没有可用价格,请求会没有费用。
    pub basis: Option<CostBasis>,
}

/// 逐个模型给出当前单价和来源,供界面展示。
pub fn effective_prices(
    conn: &Connection,
    provider_id: &str,
    models: &[String],
) -> Result<Vec<EffectivePrice>, AppError> {
    let table = load_price_table(conn)?;
    if !table.instances.iter().any(|i| i.id == provider_id) {
        return Err(AppError::not_found("Provider", provider_id));
    }
    // 两个缓存单价只有在 input 不含缓存的口径下才都会列出来。
    // 只取单价:用量按 0 算,不能留空,留空表示「没报告用量」,按 token 计价时没有结果。
    let usage = TokenUsage {
        input: Some(0),
        input_semantics: InputCacheSemantics::ExcludesCache,
        ..Default::default()
    };
    Ok(models
        .iter()
        .map(|model| EffectivePrice {
            model: model.clone(),
            basis: table
                .cost_with_basis(PriceOwner::Instance(provider_id), model, &usage)
                .map(|(_, basis)| basis),
        })
        .collect())
}

pub fn basis_json(basis: &CostBasis) -> Result<String, AppError> {
    serde_json::to_string(basis)
        .map_err(|e| AppError::internal(format!("Failed to encode cost basis: {e}")))
}

/// 表或列不存在(旧库、测试库)时返回 false。
fn can_select(conn: &Connection, columns: &str, table: &str) -> bool {
    conn.prepare(&format!("SELECT {columns} FROM {table} LIMIT 0"))
        .is_ok()
}

/// 加载整张价格表。兼容尚无 cache_*_price 列的旧表结构。
pub fn load_price_table(conn: &Connection) -> Result<PriceTable, AppError> {
    let has_records = can_select(conn, "id", "model_price_records");
    let cache_cols = if can_select(conn, "cache_read_price, cache_write_price", "model_pricing") {
        "cache_read_price, cache_write_price"
    } else {
        "NULL, NULL"
    };
    // 自定义价已迁到 model_price_records;旧表里的自定义行只在没有新表时才读。
    let filter = if has_records {
        "WHERE COALESCE(is_custom, 0) = 0"
    } else {
        ""
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT provider, model_pattern, input_price, output_price, is_custom, {cache_cols},
                id, updated_at
         FROM model_pricing {filter} ORDER BY rowid"
    ))?;
    let mut rows = stmt
        .query_map([], |r| {
            Ok(PriceRow {
                id: r.get(7)?,
                provider_id: None,
                provider: r.get(0)?,
                model_pattern: r.get(1)?,
                is_custom: r.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0,
                applies_to_any_provider: false,
                unit: PriceUnit::UsdPer1mTokens,
                price: ModelPrice {
                    input: r.get(2)?,
                    output: r.get(3)?,
                    cache_read: r.get(5)?,
                    cache_write: r.get(6)?,
                },
                request_price: 0.0,
                effective_from: r.get(8)?,
                effective_until: None,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if has_records {
        // 同一条旧价格没有分给任何供应商,说明当时就对不上。
        let unclaimed: std::collections::HashSet<String> = conn
            .prepare(
                "SELECT id FROM model_price_records r
                 WHERE provider_id IS NULL AND legacy_key IS NOT NULL AND NOT EXISTS (
                    SELECT 1 FROM model_price_records o
                    WHERE o.legacy_key = r.legacy_key AND o.provider_id IS NOT NULL)",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        rows.extend(list_records(conn, None, None)?.into_iter().map(|record| {
            let applies_to_any_provider = unclaimed.contains(&record.id);
            PriceRow {
                applies_to_any_provider,
                ..record.into()
            }
        }));
    }
    let instances = if can_select(conn, "id, name, provider_type", "providers") {
        conn.prepare("SELECT id, name, provider_type FROM providers")?
            .query_map([], |r| {
                Ok(Instance {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    provider_type: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    Ok(PriceTable { rows, instances })
}

impl From<PriceRecord> for PriceRow {
    fn from(r: PriceRecord) -> Self {
        Self {
            id: r.id,
            provider_id: r.provider_id,
            provider: r.provider_name,
            model_pattern: r.model_pattern,
            is_custom: true,
            applies_to_any_provider: false,
            unit: r.unit,
            price: ModelPrice {
                input: r.input_price.unwrap_or(0.0),
                output: r.output_price.unwrap_or(0.0),
                cache_read: r.cache_read_price,
                cache_write: r.cache_write_price,
            },
            request_price: r.request_price.unwrap_or(0.0),
            effective_from: Some(r.effective_from),
            effective_until: r.effective_until,
        }
    }
}

/// MiMo / DeepSeek 在 Claude Code 端点用 `[1m]` 之类的后缀请求长上下文,
/// 价格表按 base model id 存,匹配前要去掉后缀。
fn strip_model_qualifier(model: &str) -> &str {
    crate::providers::model_id::strip_qualifier(model)
}

/// Get the price for a specific provider + model. Matching rules: see `PriceTable::lookup`.
pub fn get_price(conn: &Connection, provider: &str, model: &str) -> Option<(f64, f64)> {
    // 签名保持 Option(网关热路径依赖);加载失败与"无价"同样返回 None,与旧实现一致。
    let table = load_price_table(conn).ok()?;
    table.lookup(provider, model).map(|p| (p.input, p.output))
}

/// Calculate cost in USD from token counts and prices.
pub fn calculate_cost(
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    input_price: f64,
    output_price: f64,
) -> f64 {
    calculate_cost_with_cache(
        input_tokens,
        output_tokens,
        None,
        None,
        &ModelPrice {
            input: input_price,
            output: output_price,
            cache_read: None,
            cache_write: None,
        },
    )
}

/// 含缓存 token 的成本(USD)。按 Anthropic 口径:`input_tokens` 不含缓存 token,
/// cache_read / cache_write 单独计费。OpenAI 口径(cached 已包含在 input 里)的调用方
/// 不应把 cached 再作为 cache_read 传入,否则会重复计费。
pub fn calculate_cost_with_cache(
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cache_read_tokens: Option<i64>,
    cache_write_tokens: Option<i64>,
    price: &ModelPrice,
) -> f64 {
    let input = input_tokens.unwrap_or(0) as f64;
    let output = output_tokens.unwrap_or(0) as f64;
    let cache_read = cache_read_tokens.unwrap_or(0) as f64;
    let cache_write = cache_write_tokens.unwrap_or(0) as f64;
    (input * price.input
        + output * price.output
        + cache_read * price.cache_read_price()
        + cache_write * price.cache_write_price())
        / 1_000_000.0
}

/// Calculate cost for a request, looking up the price from the DB.
pub fn calculate_cost_for_request(
    conn: &Connection,
    provider: &str,
    model: &str,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
) -> Option<f64> {
    calculate_cost_for_request_with_cache(
        conn,
        provider,
        model,
        input_tokens,
        output_tokens,
        None,
        None,
    )
}

/// 同 `calculate_cost_for_request`,额外计入缓存 token(Anthropic 口径,见
/// `calculate_cost_with_cache`)。
pub fn calculate_cost_for_request_with_cache(
    conn: &Connection,
    provider: &str,
    model: &str,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cache_read_tokens: Option<i64>,
    cache_write_tokens: Option<i64>,
) -> Option<f64> {
    let price = load_price_table(conn).ok()?.lookup(provider, model)?;
    Some(calculate_cost_with_cache(
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        &price,
    ))
}

/// 回填每批提交的行数:单个写事务不宜过大,避免长时间持有写锁挡住网关写日志。
const BACKFILL_BATCH_SIZE: usize = 500;

/// 给有花费却没算出金额的旧请求补算。只处理 cost 为 NULL 且能匹配到价格的行,
/// 已有 cost 的行不动,重复执行无副作用。
/// 用请求发生时的价目,计价依据标明是事后估算(`recorded_by = backfill`)。
/// 缓存 token 的口径和实时计费一致;旧的网关行没记口径、又用了缓存的,算不准就留空。
///
/// 实现:一次扫描收集需要回填的行,再按主键分批(每批一个事务)UPDATE。
/// 中途失败时已提交批次保留,连接回到 autocommit,下次启动续跑。
/// 必须在迁移完成(source / cache_* 列已存在)后、且不在外层事务里调用——
/// 启动后由后台任务执行,不挡启动。
pub fn backfill_costs(conn: &Connection) -> Result<u64, AppError> {
    let table = load_price_table(conn)?;
    let has_basis = can_select(conn, "cost_basis", "request_logs");
    let column = |name: &'static str| {
        if can_select(conn, name, "request_logs") {
            name
        } else {
            "NULL"
        }
    };
    let (timestamp, provider_id) = (column("timestamp"), column("provider_id"));
    let (excludes_cache, status_code) = (column("input_excludes_cache"), column("status_code"));
    let mut pending: Vec<(String, f64, String)> = Vec::new();
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT id, provider, model, source, input_tokens, output_tokens,
                    cache_read_tokens, cache_write_tokens, {timestamp}, {provider_id},
                    {excludes_cache}
             FROM request_logs
             WHERE cost IS NULL AND provider IS NOT NULL AND model IS NOT NULL
               AND (input_tokens IS NOT NULL OR output_tokens IS NOT NULL
                    OR {status_code} BETWEEN 200 AND 299)"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let provider: String = r.get(1)?;
            let model: String = r.get(2)?;
            let requested_at = parse_time(r.get::<_, Option<String>>(8)?.as_deref());
            let Some(found) = table.resolve_logged(
                r.get::<_, Option<String>>(9)?.as_deref(),
                &provider,
                &model,
                requested_at.unwrap_or_else(Utc::now),
            ) else {
                continue;
            };
            let source: Option<String> = r.get(3)?;
            let Some(usage) = logged_usage(
                source.as_deref(),
                r.get(10)?,
                TokenUsage {
                    input: r.get(4)?,
                    output: r.get(5)?,
                    cache_read: r.get(6)?,
                    cache_write: r.get(7)?,
                    ..Default::default()
                },
            ) else {
                continue;
            };
            let Some((cost, basis)) = found.charge(&model, &usage, CostRecordedBy::Backfill) else {
                continue;
            };
            pending.push((r.get(0)?, cost, basis_json(&basis)?));
        }
    }

    let sql = if has_basis {
        "UPDATE request_logs SET cost = ?1, cost_basis = ?3 WHERE id = ?2 AND cost IS NULL"
    } else {
        "UPDATE request_logs SET cost = ?1 WHERE id = ?2 AND cost IS NULL AND ?3 IS NOT NULL"
    };
    let mut updated = 0u64;
    for chunk in pending.chunks(BACKFILL_BATCH_SIZE) {
        // Transaction 在 commit 失败或提前返回时 Drop 会 ROLLBACK,连接不会遗留写事务。
        let tx = crate::storage::db::begin_write(conn)?;
        {
            let mut stmt = tx.prepare(sql)?;
            for (id, cost, basis) in chunk {
                updated += stmt.execute(params![cost, id, basis])? as u64;
            }
        }
        tx.commit()?;
        // 后台回填发生在启动之后,今日花费缓存可能已被读过,改了 cost 必须失效。
        crate::storage::request_logs::invalidate_cost_caches();
    }
    Ok(updated)
}

/// 还原一条记录的用量口径。分不清输入含不含缓存、又确实用了缓存的返回 None。
fn logged_usage(
    source: Option<&str>,
    excludes_cache: Option<bool>,
    usage: TokenUsage,
) -> Option<TokenUsage> {
    let is_gateway = matches!(source, None | Some("gateway"));
    let has_cache = usage.cache_read.unwrap_or(0) > 0 || usage.cache_write.unwrap_or(0) > 0;
    match (excludes_cache, source) {
        (Some(true), _) | (None, Some("claude_session")) => Some(TokenUsage {
            input_semantics: InputCacheSemantics::ExcludesCache,
            ..usage
        }),
        (Some(false), _) => Some(usage),
        (None, _) if is_gateway && has_cache => None,
        // 其他客户端日志同步时就不单算缓存。
        (None, _) => Some(TokenUsage {
            cache_read: None,
            cache_write: None,
            ..usage
        }),
    }
}

/// 内置默认价 + 各供应商当前生效的自定义价(按 token 计)。
pub fn list_all(conn: &Connection) -> Result<Vec<ModelPricing>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, provider, model_pattern, input_price, output_price, updated_at
         FROM model_pricing WHERE is_custom = 0",
    )?;
    let mut result = stmt
        .query_map([], |row| {
            Ok(ModelPricing {
                id: row.get(0)?,
                provider: row.get(1)?,
                provider_id: None,
                model_pattern: row.get(2)?,
                input_price: row.get(3)?,
                output_price: row.get(4)?,
                is_custom: false,
                updated_at: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    result.extend(
        list_records(conn, None, None)?
            .into_iter()
            .filter(|r| r.effective_until.is_none() && r.unit == PriceUnit::UsdPer1mTokens)
            .map(ModelPricing::from),
    );
    result.sort_by(|a, b| (&a.provider, &a.model_pattern).cmp(&(&b.provider, &b.model_pattern)));
    Ok(result)
}

impl From<PriceRecord> for ModelPricing {
    fn from(r: PriceRecord) -> Self {
        Self {
            id: r.id,
            provider: r.provider_name,
            provider_id: r.provider_id,
            model_pattern: r.model_pattern,
            input_price: r.input_price.unwrap_or(0.0),
            output_price: r.output_price.unwrap_or(0.0),
            is_custom: true,
            updated_at: r.effective_from,
        }
    }
}

/// 自定义价格记录表。只新增、只补结束时间,不改写历史。
pub fn create_price_records_table(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS model_price_records (
            id TEXT PRIMARY KEY,
            provider_id TEXT,
            provider_name TEXT NOT NULL,
            model_pattern TEXT NOT NULL,
            unit TEXT NOT NULL,
            input_price REAL,
            output_price REAL,
            cache_read_price REAL,
            cache_write_price REAL,
            request_price REAL,
            effective_from TEXT NOT NULL,
            effective_until TEXT,
            created_at TEXT NOT NULL,
            legacy_key TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_model_price_records_owner
            ON model_price_records (provider_id, model_pattern, effective_from);",
    )?;
    Ok(())
}

/// 价格记录(含历史),新的在前。
pub fn list_records(
    conn: &Connection,
    provider_id: Option<&str>,
    model_pattern: Option<&str>,
) -> Result<Vec<PriceRecord>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, provider_id, provider_name, model_pattern, unit, input_price, output_price,
                cache_read_price, cache_write_price, request_price, effective_from, effective_until
         FROM model_price_records
         WHERE (?1 IS NULL OR provider_id = ?1) AND (?2 IS NULL OR model_pattern = ?2)
         ORDER BY effective_from DESC, rowid DESC",
    )?;
    let rows = stmt.query_map(params![provider_id, model_pattern], |r| {
        let unit: String = r.get(4)?;
        Ok(PriceRecord {
            id: r.get(0)?,
            provider_id: r.get(1)?,
            provider_name: r.get(2)?,
            model_pattern: r.get(3)?,
            unit: PriceUnit::parse(&unit).ok_or_else(|| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    format!("unknown price unit {unit}").into(),
                )
            })?,
            input_price: r.get(5)?,
            output_price: r.get(6)?,
            cache_read_price: r.get(7)?,
            cache_write_price: r.get(8)?,
            request_price: r.get(9)?,
            effective_from: r.get(10)?,
            effective_until: r.get(11)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 设价并补算之前没有价格的请求。价格已经存下,补算失败不算保存失败:下次启动会再补。
pub fn save_price(conn: &Connection, input: SetModelPriceInput) -> Result<PriceRecord, AppError> {
    let record = set_price(conn, input)?;
    if let Err(e) = backfill_costs(conn) {
        eprintln!("[cost-backfill] backfill after price change failed: {e}");
    }
    Ok(record)
}

/// 为一个供应商的一个模型设价。已记录的请求成本不受影响。
pub fn set_price(conn: &Connection, input: SetModelPriceInput) -> Result<PriceRecord, AppError> {
    let model_pattern = input.model_pattern.trim().to_string();
    if model_pattern.is_empty() {
        return Err(AppError::validation("Model is required"));
    }
    let provider = crate::storage::providers::get_by_id(conn, &input.provider_id)?;
    let effective_from = match input.effective_from.as_deref() {
        None => Utc::now(),
        Some(raw) => parse_time(Some(raw))
            .ok_or_else(|| AppError::validation("effective_from must be an RFC 3339 time"))?,
    };
    if effective_from > Utc::now() {
        return Err(AppError::validation(
            "effective_from cannot be in the future",
        ));
    }
    let per_token = input.unit == PriceUnit::UsdPer1mTokens;
    let required = if per_token {
        vec![input.input_price, input.output_price]
    } else {
        vec![input.request_price]
    };
    let unused = if per_token {
        vec![input.request_price]
    } else {
        vec![
            input.input_price,
            input.output_price,
            input.cache_read_price,
            input.cache_write_price,
        ]
    };
    if required.iter().any(Option::is_none) || unused.iter().any(Option::is_some) {
        return Err(AppError::validation(
            "The prices given do not match the pricing unit",
        ));
    }
    let record = PriceRecord {
        id: uuid::Uuid::new_v4().to_string(),
        provider_id: Some(provider.id),
        provider_name: provider.name,
        model_pattern,
        unit: input.unit,
        input_price: input.input_price,
        output_price: input.output_price,
        cache_read_price: input.cache_read_price,
        cache_write_price: input.cache_write_price,
        request_price: input.request_price,
        effective_from: effective_from.to_rfc3339(),
        effective_until: None,
    };
    append_record(conn, record, None)
}

/// 新增一条记录并结束同一供应商同一模型的上一条。价格没变时返回原记录。
fn append_record(
    conn: &Connection,
    record: PriceRecord,
    legacy_key: Option<&str>,
) -> Result<PriceRecord, AppError> {
    let prices = [
        record.input_price,
        record.output_price,
        record.cache_read_price,
        record.cache_write_price,
        record.request_price,
    ];
    if prices.iter().flatten().any(|p| !p.is_finite() || *p < 0.0) {
        return Err(AppError::validation("Prices must be zero or positive"));
    }
    crate::storage::route_profiles::in_savepoint(conn, |c| {
        let history: Vec<_> = list_records(c, None, Some(&record.model_pattern))?
            .into_iter()
            .filter(|r| {
                r.provider_id == record.provider_id
                    && (r.provider_id.is_some()
                        || r.provider_name.eq_ignore_ascii_case(&record.provider_name))
            })
            .collect();
        let start = parse_time(Some(&record.effective_from));
        // 结束时间也算:不能让新记录和已结束的记录在时间上重叠。
        let latest = history
            .iter()
            .flat_map(|r| {
                [
                    parse_time(Some(&r.effective_from)),
                    parse_time(r.effective_until.as_deref()),
                ]
            })
            .flatten()
            .max();
        if latest > start {
            return Err(AppError::validation(
                "effective_from cannot be earlier than the latest recorded price change",
            ));
        }
        if let Some(current) = history.iter().find(|r| r.effective_until.is_none()) {
            let current_prices = [
                current.input_price,
                current.output_price,
                current.cache_read_price,
                current.cache_write_price,
                current.request_price,
            ];
            if current.unit == record.unit && current_prices == prices {
                return Ok(current.clone());
            }
            c.execute(
                "UPDATE model_price_records SET effective_until = ?1 WHERE id = ?2",
                params![&record.effective_from, &current.id],
            )?;
        }
        c.execute(
            "INSERT INTO model_price_records (id, provider_id, provider_name, model_pattern, unit,
                input_price, output_price, cache_read_price, cache_write_price, request_price,
                effective_from, created_at, legacy_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                &record.id,
                &record.provider_id,
                &record.provider_name,
                &record.model_pattern,
                record.unit.as_str(),
                record.input_price,
                record.output_price,
                record.cache_read_price,
                record.cache_write_price,
                record.request_price,
                &record.effective_from,
                Utc::now().to_rfc3339(),
                legacy_key,
            ],
        )?;
        Ok(record)
    })
}

/// 停用一条自定义价,之后恢复使用内置默认价。历史保留。已停用或不存在返回 false。
pub fn end_price(conn: &Connection, record_id: &str) -> Result<bool, AppError> {
    let changed = conn.execute(
        "UPDATE model_price_records SET effective_until = ?1
         WHERE id = ?2 AND effective_until IS NULL",
        params![Utc::now().to_rfc3339(), record_id],
    )?;
    Ok(changed > 0)
}

/// 旧接口和旧数据只有一段供应商文字,可能是名字也可能是类型。
/// 名字对得上就归这些供应商;否则归该类型的全部现有供应商,外加一份不挂供应商的记录
/// 给客户端日志同步用。
fn owners_of_label(
    conn: &Connection,
    label: &str,
) -> Result<Vec<(Option<String>, String)>, AppError> {
    let instances = load_price_table(conn)?.instances;
    let pick = |matches: &dyn Fn(&Instance) -> bool| {
        instances
            .iter()
            .filter(|i| matches(i))
            .map(|i| (Some(i.id.clone()), i.name.clone()))
            .collect::<Vec<_>>()
    };
    let by_name = pick(&|i| i.name.eq_ignore_ascii_case(label));
    if !by_name.is_empty() {
        return Ok(by_name);
    }
    let mut owners = vec![(None, label.to_string())];
    owners.extend(pick(&|i| i.provider_type.eq_ignore_ascii_case(label)));
    Ok(owners)
}

/// 把旧表的自定义价转成价格记录。每次启动执行,已转过的(同一行、同一修改时间)跳过。
pub fn migrate_legacy_custom_prices(conn: &Connection) -> Result<usize, AppError> {
    type LegacyRow = (String, String, String, String, [Option<f64>; 4]);
    let legacy: Vec<LegacyRow> = conn
        .prepare(
            "SELECT id, provider, model_pattern, updated_at, input_price, output_price,
                    cache_read_price, cache_write_price
             FROM model_pricing WHERE is_custom = 1",
        )?
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                [r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?],
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut migrated = 0;
    for (id, label, model_pattern, updated_at, [input, output, cache_read, cache_write]) in legacy {
        let key = format!("{id}@{updated_at}");
        let done: i64 = conn.query_row(
            "SELECT COUNT(*) FROM model_price_records WHERE legacy_key = ?1",
            [&key],
            |r| r.get(0),
        )?;
        if done > 0 {
            continue;
        }
        let effective_from = parse_time(Some(&updated_at)).unwrap_or_else(Utc::now);
        for (provider_id, provider_name) in owners_of_label(conn, &label)? {
            let record = PriceRecord {
                id: uuid::Uuid::new_v4().to_string(),
                provider_id,
                provider_name,
                model_pattern: model_pattern.clone(),
                unit: PriceUnit::UsdPer1mTokens,
                input_price: input,
                output_price: output,
                cache_read_price: cache_read,
                cache_write_price: cache_write,
                request_price: None,
                effective_from: effective_from.to_rfc3339(),
                effective_until: None,
            };
            match append_record(conn, record, Some(&key)) {
                Ok(_) => migrated += 1,
                // 已有更新的价格,或旧值本身非法(负数):不能挡住启动,保留旧表原样。
                Err(e) if e.code == "VALIDATION_ERROR" => {
                    eprintln!("[pricing] skipped legacy price {id}: {}", e.message);
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(migrated)
}

/// 旧界面的改价入口:按供应商文字找到对应的供应商,为每一个新增价格记录。
pub fn upsert_custom(
    conn: &Connection,
    provider: &str,
    model_pattern: &str,
    input_price: f64,
    output_price: f64,
) -> Result<ModelPricing, AppError> {
    let mut saved = Vec::new();
    crate::storage::route_profiles::in_savepoint(conn, |c| {
        for (provider_id, provider_name) in owners_of_label(c, provider)? {
            // 这个入口没有缓存价,沿用当前设置。
            let current = list_records(c, None, Some(model_pattern))?
                .into_iter()
                .find(|r| {
                    r.effective_until.is_none()
                        && r.provider_id == provider_id
                        && r.provider_name.eq_ignore_ascii_case(&provider_name)
                });
            let record = PriceRecord {
                id: uuid::Uuid::new_v4().to_string(),
                provider_id,
                provider_name,
                model_pattern: model_pattern.to_string(),
                unit: PriceUnit::UsdPer1mTokens,
                input_price: Some(input_price),
                output_price: Some(output_price),
                cache_read_price: current.as_ref().and_then(|r| r.cache_read_price),
                cache_write_price: current.as_ref().and_then(|r| r.cache_write_price),
                request_price: None,
                effective_from: Utc::now().to_rfc3339(),
                effective_until: None,
            };
            saved.push(append_record(c, record, None)?);
        }
        Ok(())
    })?;
    saved
        .into_iter()
        .next()
        .map(ModelPricing::from)
        .ok_or_else(|| AppError::internal("No price record was written"))
}

/// Delete a custom pricing entry. Cannot delete built-in defaults.
pub fn delete_custom(conn: &Connection, id: &str) -> Result<bool, AppError> {
    end_price(conn, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE model_pricing (
                id TEXT PRIMARY KEY,
                provider TEXT NOT NULL,
                model_pattern TEXT NOT NULL,
                input_price REAL NOT NULL,
                output_price REAL NOT NULL,
                is_custom INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            )",
        )
        .unwrap();
        create_price_records_table(&conn).unwrap();
        conn
    }

    #[test]
    fn test_ensure_defaults() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        let all = list_all(&conn).unwrap();
        assert!(all.len() >= 10);
        assert!(all.iter().all(|p| !p.is_custom));
    }

    #[test]
    fn test_get_price_exact() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        let price = get_price(&conn, "deepseek", "deepseek-v4-pro");
        assert!(price.is_some());
        let (inp, out) = price.unwrap();
        assert!((inp - 2.0).abs() < 0.01);
        assert!((out - 8.0).abs() < 0.01);
    }

    #[test]
    fn model_only_fallback_when_provider_name_mismatches() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        // provider 实例名（"anthropic_official"）和 pricing 的类型名（"deepseek"）对不上，
        // 但 model 名全局唯一——应靠 model-only 兜底命中。这是真实主路径：provider
        // 实例名几乎从不等于 pricing 的类型名，否则全部成本算成 0。
        let price = get_price(&conn, "anthropic_official", "deepseek-v4-pro");
        assert!(price.is_some(), "应靠 model-only 兜底命中价格");
        assert!((price.unwrap().0 - 2.0).abs() < 0.01);

        // 带 qualifier 的也要能兜底到 base。
        let q = get_price(&conn, "some_proxy", "deepseek-v4-pro[1m]");
        assert!(q.is_some(), "qualifier 去除后应靠 model-only 命中");
    }

    #[test]
    fn model_only_strips_vendor_prefix() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        // OpenRouter 风格 "vendor/model" id（如 "z-ai/glm-5.3"）应去掉前缀后匹配到目录里的 glm-5.3。
        let p = get_price(&conn, "some_proxy", "z-ai/glm-5.3");
        assert!(p.is_some(), "应去 vendor 前缀后命中 glm-5.3");
        // 不硬编码具体价格(catalog 调价会让断言变脆),改为对齐直接查 glm-5.3 的结果,
        // 验证"前缀被剥离后命中同一条目"这一真实意图。
        let direct = get_price(&conn, "some_proxy", "glm-5.3");
        assert_eq!(p, direct, "去前缀后应命中与 glm-5.3 相同的价格条目");
    }

    #[test]
    fn mimo_defaults_present() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        let (inp, out) = get_price(&conn, "mimo", "mimo-v2.5-pro").expect("v2.5-pro priced");
        assert!((inp - 0.435).abs() < 1e-4);
        assert!((out - 0.87).abs() < 1e-4);

        let (inp, out) = get_price(&conn, "mimo", "mimo-v2-flash").expect("flash priced");
        assert!((inp - 0.10).abs() < 1e-4);
        assert!((out - 0.30).abs() < 1e-4);

        // TTS family is free
        let (inp, out) = get_price(&conn, "mimo", "mimo-v2.5-tts").expect("tts priced");
        assert_eq!(inp, 0.0);
        assert_eq!(out, 0.0);
    }

    #[test]
    fn qualifier_suffix_strips_to_base_id() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        // [1m] suffix used by Claude Code path on MiMo / DeepSeek must
        // still match the base-id price entry.
        let mimo = get_price(&conn, "mimo", "mimo-v2.5-pro[1m]")
            .expect("mimo-v2.5-pro[1m] should resolve to mimo-v2.5-pro");
        let ds = get_price(&conn, "deepseek", "deepseek-v4-pro[1m]")
            .expect("deepseek-v4-pro[1m] should resolve to deepseek-v4-pro");
        assert!((mimo.0 - 0.435).abs() < 1e-4);
        assert!((ds.0 - 2.0).abs() < 1e-4);
    }

    #[test]
    fn unknown_qualifier_falls_through_to_base() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        // Any qualifier is stripped before matching; bogus qualifier still resolves.
        let price = get_price(&conn, "mimo", "mimo-v2.5-pro[128k]");
        assert!(price.is_some());
    }

    #[test]
    fn test_get_price_wildcard() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        let price = get_price(&conn, "groq", "llama-3.3-70b");
        assert!(price.is_some());
        let (inp, out) = price.unwrap();
        assert!((inp - 0.0).abs() < 0.01);
        assert!((out - 0.0).abs() < 0.01);
    }

    #[test]
    fn test_get_price_unknown() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        assert!(get_price(&conn, "unknown_provider", "unknown_model").is_none());
    }

    #[test]
    fn test_calculate_cost() {
        // 1000 input tokens at $2/1M + 500 output tokens at $8/1M
        let cost = calculate_cost(Some(1000), Some(500), 2.0, 8.0);
        assert!((cost - 0.006).abs() < 0.0001);
    }

    #[test]
    fn test_custom_overrides_default() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        upsert_custom(&conn, "deepseek", "deepseek-v4-pro", 99.0, 99.0).unwrap();
        let price = get_price(&conn, "deepseek", "deepseek-v4-pro").unwrap();
        assert!((price.0 - 99.0).abs() < 0.01);
    }

    #[test]
    fn custom_price_of_one_provider_never_leaks_to_another() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        let builtin = get_price(&conn, "provider-b", "deepseek-v4-pro");
        upsert_custom(&conn, "provider-a", "deepseek-v4-pro", 99.0, 99.0).unwrap();
        upsert_custom(&conn, "provider-a", "only-a-model", 7.0, 7.0).unwrap();
        assert_eq!(
            get_price(&conn, "provider-b", "deepseek-v4-pro"),
            builtin,
            "B 只能用内置默认价"
        );
        assert_eq!(get_price(&conn, "provider-b", "only-a-model"), None);
    }

    fn full_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        conn
    }

    fn provider(conn: &Connection, name: &str, provider_type: &str) -> String {
        crate::storage::providers::create(
            conn,
            crate::models::provider::CreateProviderInput {
                name: name.into(),
                provider_type: provider_type.into(),
                base_url: "https://api.example.com/v1".into(),
                default_model: "m".into(),
                protocol: r#"["openai_chat_completions"]"#.into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id
    }

    fn token_price(provider_id: &str, model: &str, input: f64, output: f64) -> SetModelPriceInput {
        SetModelPriceInput {
            provider_id: provider_id.into(),
            model_pattern: model.into(),
            unit: PriceUnit::UsdPer1mTokens,
            input_price: Some(input),
            output_price: Some(output),
            cache_read_price: None,
            cache_write_price: None,
            request_price: None,
            effective_from: None,
        }
    }

    fn one_million_in() -> TokenUsage {
        TokenUsage {
            input: Some(1_000_000),
            output: Some(0),
            ..Default::default()
        }
    }

    fn quote(conn: &Connection, provider_id: &str, model: &str) -> (f64, CostBasis) {
        let (cost, json) = cost_with_basis(conn, provider_id, model, &one_million_in())
            .unwrap()
            .unwrap();
        (cost, serde_json::from_str(&json).unwrap())
    }

    #[test]
    fn two_instances_of_the_same_type_keep_their_own_prices() {
        let conn = full_db();
        let a = provider(&conn, "A", "deepseek");
        let b = provider(&conn, "B", "deepseek");
        set_price(&conn, token_price(&a, "deepseek-v4-pro", 99.0, 99.0)).unwrap();
        assert_eq!(quote(&conn, &a, "deepseek-v4-pro").0, 99.0);
        let (cost, basis) = quote(&conn, &b, "deepseek-v4-pro");
        assert_eq!(cost, 2.0);
        assert_eq!(basis.source, PriceSource::Builtin);

        // 同名供应商价格不同时无法判断,不猜。
        let twin = provider(&conn, "a", "deepseek");
        assert_eq!(get_price(&conn, "A", "deepseek-v4-pro"), None);
        set_price(&conn, token_price(&twin, "deepseek-v4-pro", 99.0, 99.0)).unwrap();
        assert_eq!(get_price(&conn, "A", "deepseek-v4-pro"), Some((99.0, 99.0)));
    }

    #[test]
    fn changing_a_price_appends_history_and_stopping_restores_the_builtin() {
        let conn = full_db();
        let a = provider(&conn, "A", "deepseek");
        let first = set_price(&conn, token_price(&a, "deepseek-v4-pro", 5.0, 5.0)).unwrap();
        let same = set_price(&conn, token_price(&a, "deepseek-v4-pro", 5.0, 5.0)).unwrap();
        assert_eq!(same.id, first.id, "价格没变不产生新记录");
        let second = set_price(&conn, token_price(&a, "deepseek-v4-pro", 6.0, 6.0)).unwrap();

        let history = list_records(&conn, Some(&a), Some("deepseek-v4-pro")).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].id, second.id);
        assert_eq!(history[1].input_price, Some(5.0), "旧记录原样保留");
        assert_eq!(
            history[1].effective_until.as_ref(),
            Some(&second.effective_from)
        );

        assert!(end_price(&conn, &second.id).unwrap());
        assert!(!end_price(&conn, &second.id).unwrap());
        assert_eq!(quote(&conn, &a, "deepseek-v4-pro").0, 2.0);
        assert_eq!(list_records(&conn, Some(&a), None).unwrap().len(), 2);
    }

    #[test]
    fn per_request_pricing_replaces_token_pricing() {
        let conn = full_db();
        let a = provider(&conn, "A", "custom_openai_compatible");
        set_price(&conn, token_price(&a, "img", 5.0, 5.0)).unwrap();
        let mut per_request = token_price(&a, "img", 0.0, 0.0);
        per_request.unit = PriceUnit::UsdPerRequest;
        per_request.request_price = Some(0.04);
        assert_eq!(
            set_price(&conn, per_request.clone()).unwrap_err().code,
            "VALIDATION_ERROR",
            "两种单位的价格不能混填"
        );
        per_request.input_price = None;
        per_request.output_price = None;
        set_price(&conn, per_request).unwrap();
        let (cost, basis) = quote(&conn, &a, "img");
        assert_eq!(cost, 0.04);
        assert_eq!(basis.unit, PriceUnit::UsdPerRequest);
        assert_eq!(basis.request_price, Some(0.04));
        assert_eq!(basis.input_price, None);
        assert_eq!(get_price(&conn, "A", "img"), None);
    }

    #[test]
    fn invalid_prices_and_times_are_rejected() {
        let conn = full_db();
        let a = provider(&conn, "A", "deepseek");
        set_price(&conn, token_price(&a, "m", 1.0, 1.0)).unwrap();
        let with = |change: &dyn Fn(&mut SetModelPriceInput)| {
            let mut input = token_price(&a, "m", 2.0, 2.0);
            change(&mut input);
            set_price(&conn, input).map(|_| ()).map_err(|e| e.code)
        };
        let invalid = Err("VALIDATION_ERROR".to_string());
        assert_eq!(with(&|i| i.input_price = Some(-1.0)), invalid);
        assert_eq!(with(&|i| i.output_price = Some(f64::NAN)), invalid);
        assert_eq!(with(&|i| i.output_price = None), invalid);
        assert_eq!(with(&|i| i.model_pattern = " ".into()), invalid);
        let at = |raw: &str| {
            let raw = raw.to_string();
            move |i: &mut SetModelPriceInput| i.effective_from = Some(raw.clone())
        };
        assert_eq!(with(&at("yesterday")), invalid);
        assert_eq!(with(&at("2999-01-01T00:00:00Z")), invalid);
        assert_eq!(with(&at("2020-01-01T00:00:00Z")), invalid, "不能改写历史");
        assert_eq!(list_records(&conn, Some(&a), None).unwrap().len(), 1);
    }

    #[test]
    fn basis_states_the_unit_prices_actually_used() {
        let conn = full_db();
        let a = provider(&conn, "A", "anthropic");
        let mut input = token_price(&a, "c", 10.0, 20.0);
        input.cache_write_price = Some(12.0);
        let record = set_price(&conn, input).unwrap();
        let usage = TokenUsage {
            input: Some(100),
            output: Some(10),
            cache_read: Some(1000),
            cache_write: Some(50),
            input_semantics: InputCacheSemantics::ExcludesCache,
        };
        let (cost, json) = cost_with_basis(&conn, &a, "c", &usage).unwrap().unwrap();
        let b: CostBasis = serde_json::from_str(&json).unwrap();
        let by_basis = (100.0 * b.input_price.unwrap()
            + 10.0 * b.output_price.unwrap()
            + 1000.0 * b.cache_read_price.unwrap()
            + 50.0 * b.cache_write_price.unwrap())
            / 1e6;
        assert!((cost - by_basis).abs() < 1e-12, "依据里的单价能复算出成本");
        assert_eq!(b.price_id, record.id);
        assert_eq!(b.effective_from, Some(record.effective_from));
        assert_eq!(b.recorded_by, CostRecordedBy::Realtime);
        assert!(!b.retroactive);
    }

    #[test]
    fn effective_prices_follow_the_same_rules_as_billing() {
        let conn = full_db();
        let a = provider(&conn, "A", "custom_openai_compatible");
        let any = set_price(&conn, token_price(&a, "*", 1.0, 2.0)).unwrap();
        let own = set_price(&conn, token_price(&a, "own", 3.0, 4.0)).unwrap();
        let b = provider(&conn, "B", "custom_openai_compatible");
        let models = ["own".to_string(), "other".to_string()];

        let prices = effective_prices(&conn, &a, &models).unwrap();
        let found: Vec<_> = prices
            .iter()
            .map(|p| (p.model.as_str(), p.basis.as_ref().unwrap().price_id.clone()))
            .collect();
        assert_eq!(found, [("own", own.id), ("other", any.id)]);

        let unpriced = effective_prices(&conn, &b, &models[..1]).unwrap();
        assert!(
            unpriced[0].basis.is_none(),
            "没有价格要说清楚,不能当成 0 元"
        );
        assert!(effective_prices(&conn, "missing", &models).is_err());
    }

    fn insert_log(conn: &Connection, id: &str, provider: &str, at: &str, cost: Option<f64>) {
        conn.execute(
            "INSERT INTO request_logs (id, request_id, timestamp, provider, model, input_tokens, output_tokens, cost)
             VALUES (?1, ?1, ?2, ?3, 'own-model', 1000000, 0, ?4)",
            params![id, at, provider, cost],
        )
        .unwrap();
    }

    #[test]
    fn backfill_uses_the_price_of_that_time_and_says_it_is_an_estimate() {
        let conn = full_db();
        let a = provider(&conn, "A", "custom_openai_compatible");
        for (at, price) in [("2026-01-01T00:00:00Z", 1.0), ("2026-02-01T00:00:00Z", 3.0)] {
            let mut input = token_price(&a, "own-model", price, price);
            input.effective_from = Some(at.into());
            set_price(&conn, input).unwrap();
        }
        insert_log(&conn, "before", "A", "2025-12-01T00:00:00Z", None);
        insert_log(&conn, "first", "A", "2026-01-15T00:00:00Z", None);
        insert_log(&conn, "second", "A", "2026-02-15T00:00:00Z", None);
        insert_log(&conn, "recorded", "A", "2026-02-15T00:00:00Z", Some(42.0));
        assert_eq!(backfill_costs(&conn).unwrap(), 3);

        let read = |id: &str| -> (f64, Option<CostBasis>) {
            conn.query_row(
                "SELECT cost, cost_basis FROM request_logs WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .map(|(cost, json)| (cost, json.map(|j| serde_json::from_str(&j).unwrap())))
            .unwrap()
        };
        for (id, cost, retroactive) in [
            ("before", 1.0, true),
            ("first", 1.0, false),
            ("second", 3.0, false),
        ] {
            let (actual, basis) = read(id);
            let basis = basis.unwrap();
            assert_eq!(actual, cost, "{id}");
            assert_eq!(basis.recorded_by, CostRecordedBy::Backfill);
            assert_eq!(basis.retroactive, retroactive, "{id}");
        }
        assert_eq!(read("recorded"), (42.0, None), "已记录的成本不动");

        // 再改价、再回填,已有成本都不变。
        set_price(&conn, token_price(&a, "own-model", 50.0, 50.0)).unwrap();
        assert_eq!(backfill_costs(&conn).unwrap(), 0);
        assert_eq!(read("second").0, 3.0);
    }

    fn log_row(conn: &Connection, id: &str, provider: &str, provider_id: Option<&str>) {
        insert_log(conn, id, provider, "2026-02-15T00:00:00Z", None);
        conn.execute(
            "UPDATE request_logs SET provider_id = ?1, status_code = 200 WHERE id = ?2",
            params![provider_id, id],
        )
        .unwrap();
    }

    fn cost_of(conn: &Connection, id: &str) -> Option<f64> {
        conn.query_row("SELECT cost FROM request_logs WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    }

    #[test]
    fn backfill_charges_the_provider_that_served_the_request_not_its_namesake() {
        let conn = full_db();
        let old = provider(&conn, "Relay", "custom_openai_compatible");
        log_row(&conn, "old", "Relay", Some(&old));
        conn.execute(
            "UPDATE providers SET name = 'Renamed' WHERE id = ?1",
            [&old],
        )
        .unwrap();
        let namesake = provider(&conn, "Relay", "custom_openai_compatible");
        save_price(&conn, token_price(&namesake, "own-model", 9.0, 9.0)).unwrap();
        assert_eq!(cost_of(&conn, "old"), None, "不能用同名新供应商的价格");
        save_price(&conn, token_price(&old, "own-model", 1.0, 1.0)).unwrap();
        assert_eq!(cost_of(&conn, "old"), Some(1.0));
        // 供应商删掉以后,它自己的旧请求仍按它的价格算。
        log_row(&conn, "after-delete", "Relay", Some(&old));
        crate::storage::providers::delete(&conn, &old).unwrap();
        backfill_costs(&conn).unwrap();
        assert_eq!(cost_of(&conn, "after-delete"), Some(1.0));
    }

    #[test]
    fn backfill_counts_cached_tokens_like_realtime_billing_or_leaves_it_unknown() {
        let conn = full_db();
        let a = provider(&conn, "A", "custom_openai_compatible");
        for (id, excludes) in [("anthropic", Some(1)), ("openai", Some(0)), ("old", None)] {
            log_row(&conn, id, "A", Some(&a));
            conn.execute(
                "UPDATE request_logs SET cache_read_tokens = 1000000, input_excludes_cache = ?1
                 WHERE id = ?2",
                params![excludes, id],
            )
            .unwrap();
        }
        let mut price = token_price(&a, "own-model", 10.0, 10.0);
        price.cache_read_price = Some(2.0);
        save_price(&conn, price).unwrap();
        assert_eq!(cost_of(&conn, "anthropic"), Some(12.0), "缓存另外收费");
        assert_eq!(cost_of(&conn, "openai"), Some(2.0), "输入全是缓存命中");
        assert_eq!(
            cost_of(&conn, "old"),
            None,
            "旧记录分不清口径,不写一个偏低的数"
        );
    }

    #[test]
    fn per_request_price_applies_even_without_reported_usage() {
        let conn = full_db();
        let a = provider(&conn, "A", "custom_openai_compatible");
        log_row(&conn, "ok", "A", Some(&a));
        log_row(&conn, "failed", "A", Some(&a));
        conn.execute_batch(
            "UPDATE request_logs SET input_tokens = NULL, output_tokens = NULL;
             UPDATE request_logs SET status_code = 502 WHERE id = 'failed';",
        )
        .unwrap();
        save_price(
            &conn,
            SetModelPriceInput {
                unit: PriceUnit::UsdPerRequest,
                input_price: None,
                output_price: None,
                request_price: Some(0.5),
                ..token_price(&a, "own-model", 0.0, 0.0)
            },
        )
        .unwrap();
        assert_eq!(cost_of(&conn, "ok"), Some(0.5));
        assert_eq!(cost_of(&conn, "failed"), None);
    }

    #[test]
    fn legacy_price_with_an_unknown_provider_label_still_matches_by_model() {
        let conn = full_db();
        let relay = provider(&conn, "MyRelay", "custom_openai_compatible");
        conn.execute_batch(
            "INSERT INTO model_pricing (id, provider, model_pattern, input_price, output_price, is_custom, updated_at)
             VALUES ('custom_vendorx_foo', 'vendorx', 'foo', 3.0, 3.0, 1, '2026-01-01T00:00:00+00:00');",
        )
        .unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        assert_eq!(
            quote(&conn, &relay, "foo").0,
            3.0,
            "升级前就是按模型名匹配的"
        );
        // 给这个供应商单独设价后,用它自己的。
        set_price(&conn, token_price(&relay, "foo", 7.0, 7.0)).unwrap();
        assert_eq!(quote(&conn, &relay, "foo").0, 7.0);
    }

    #[test]
    fn deleted_provider_keeps_its_price_for_its_own_old_requests() {
        let conn = full_db();
        let a = provider(&conn, "A", "custom_openai_compatible");
        set_price(&conn, token_price(&a, "own-model", 4.0, 4.0)).unwrap();
        crate::storage::providers::delete(&conn, &a).unwrap();
        assert_eq!(get_price(&conn, "A", "own-model"), Some((4.0, 4.0)));
        assert_eq!(get_price(&conn, "B", "own-model"), None);
    }

    #[test]
    fn legacy_custom_prices_move_to_matching_providers_once() {
        let conn = full_db();
        let named = provider(&conn, "Relay", "custom_openai_compatible");
        let typed = provider(&conn, "Claude 1", "anthropic");
        let other = provider(&conn, "Other", "custom_openai_compatible");
        conn.execute_batch(
            "INSERT INTO model_pricing (id, provider, model_pattern, input_price, output_price, is_custom, updated_at)
             VALUES ('custom_relay_x', 'relay', 'x', 1.0, 1.0, 1, '2026-01-01T00:00:00+00:00'),
                    ('custom_anthropic_x', 'anthropic', 'x', 2.0, 2.0, 1, '2026-01-01T00:00:00+00:00'),
                    ('custom_bad', 'relay', 'bad', -1.0, 1.0, 1, '2026-01-01T00:00:00+00:00');",
        )
        .unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        assert_eq!(quote(&conn, &named, "x").0, 1.0);
        assert_eq!(quote(&conn, &typed, "x").0, 2.0);
        assert_eq!(
            get_price(&conn, "anthropic_official", "x"),
            Some((2.0, 2.0)),
            "官方账号的日志同步沿用该类型的旧自定义价"
        );
        assert!(cost_with_basis(&conn, &other, "x", &one_million_in())
            .unwrap()
            .is_none());

        // 停用后重启不会复活。
        let record = list_records(&conn, Some(&named), Some("x")).unwrap()[0].clone();
        assert_eq!(record.effective_from, "2026-01-01T00:00:00+00:00");
        end_price(&conn, &record.id).unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        assert_eq!(get_price(&conn, "Relay", "x"), None);
    }

    #[test]
    fn test_delete_custom() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        let saved = upsert_custom(&conn, "test", "model", 1.0, 2.0).unwrap();
        assert!(delete_custom(&conn, &saved.id).unwrap());
        assert_eq!(get_price(&conn, "test", "model"), None);
        assert!(!delete_custom(&conn, "default_deepseek_deepseek-v4-pro").unwrap());
        // can't delete defaults
    }

    #[test]
    fn calculate_cost_with_cache_uses_anthropic_style_defaults() {
        // 未知缓存价:cache_read = input × 0.1,cache_write = input × 1.25。
        let price = ModelPrice {
            input: 3.0,
            output: 15.0,
            cache_read: None,
            cache_write: None,
        };
        let cost =
            calculate_cost_with_cache(Some(1000), Some(500), Some(10_000), Some(2000), &price);
        // (1000×3 + 500×15 + 10000×0.3 + 2000×3.75) / 1e6
        assert!((cost - 0.021).abs() < 1e-12, "cost={cost}");
    }

    #[test]
    fn calculate_cost_with_cache_prefers_explicit_cache_prices() {
        let price = ModelPrice {
            input: 3.0,
            output: 15.0,
            cache_read: Some(0.5),
            cache_write: Some(6.0),
        };
        let cost = calculate_cost_with_cache(None, None, Some(1_000_000), Some(1_000_000), &price);
        assert!((cost - 6.5).abs() < 1e-12, "cost={cost}");
    }

    #[test]
    fn calculate_cost_without_cache_tokens_is_unchanged() {
        let price = ModelPrice {
            input: 2.0,
            output: 8.0,
            cache_read: None,
            cache_write: None,
        };
        let a = calculate_cost(Some(1000), Some(500), 2.0, 8.0);
        let b = calculate_cost_with_cache(Some(1000), Some(500), None, None, &price);
        assert!((a - b).abs() < 1e-15);
        assert!((a - 0.006).abs() < 1e-12);
    }

    #[test]
    fn calculate_cost_for_request_with_cache_reads_cache_columns() {
        let conn = setup_db();
        conn.execute_batch(
            "ALTER TABLE model_pricing ADD COLUMN cache_read_price REAL;
             ALTER TABLE model_pricing ADD COLUMN cache_write_price REAL;
             INSERT INTO model_pricing (id, provider, model_pattern, input_price, output_price, is_custom, updated_at, cache_read_price, cache_write_price)
             VALUES ('x', 'anthropic', 'claude-test', 3.0, 15.0, 0, '', 0.3, NULL);",
        )
        .unwrap();
        let cost = calculate_cost_for_request_with_cache(
            &conn,
            "anthropic_official",
            "claude-test",
            Some(0),
            Some(0),
            Some(1_000_000),
            Some(1_000_000),
        )
        .unwrap();
        // read 显式 0.3;write 缺省 3.0 × 1.25 = 3.75
        assert!((cost - 4.05).abs() < 1e-12, "cost={cost}");
    }

    #[test]
    fn price_table_lookup_follows_priority_rules() {
        // 规则与原 SQL 版 get_price 一致:
        // (跨 provider 时只用内置默认价)
        // provider 精确(custom 优先) → 去 qualifier → provider 通配 → 跨 provider 按 model。
        let rows = vec![
            PriceRow::test("deepseek", "deepseek-v4-pro", false, 2.0, 8.0),
            PriceRow::test("DeepSeek", "deepseek-v4-pro", true, 9.0, 9.0),
            PriceRow::test("groq", "*", false, 0.0, 0.0),
            PriceRow::test("other", "llama-3.3-70b", false, 5.0, 5.0),
            PriceRow::test("zhipu", "glm-5", false, 1.0, 3.0),
            PriceRow::test("mimo", "mimo-v2.5-pro", false, 0.435, 0.87),
        ];
        let table = PriceTable::from_rows(rows);
        let p = |prov: &str, model: &str| table.lookup(prov, model).map(|m| (m.input, m.output));
        assert_eq!(
            p("deepseek", "deepseek-v4-pro"),
            Some((9.0, 9.0)),
            "custom 优先,provider 大小写不敏感"
        );
        assert_eq!(
            p("mimo", "mimo-v2.5-pro[1m]"),
            Some((0.435, 0.87)),
            "去 qualifier"
        );
        assert_eq!(
            p("groq", "llama-3.3-70b"),
            Some((0.0, 0.0)),
            "本 provider 通配优先于跨 provider 同名"
        );
        assert_eq!(
            p("proxy", "llama-3.3-70b"),
            Some((5.0, 5.0)),
            "跨 provider 按 model"
        );
        assert_eq!(p("proxy", "z-ai/glm-5"), Some((1.0, 3.0)), "去 vendor 前缀");
        assert_eq!(
            p("proxy", "deepseek-v4-pro[1m]"),
            Some((2.0, 8.0)),
            "跨 provider 只用内置默认价"
        );
        assert_eq!(p("proxy", "unknown"), None);
    }

    #[test]
    fn get_price_matches_price_table_lookup_on_defaults() {
        let conn = setup_db();
        ensure_defaults(&conn).unwrap();
        upsert_custom(&conn, "deepseek", "deepseek-v4-pro", 99.0, 99.0).unwrap();
        let table = load_price_table(&conn).unwrap();
        for (prov, model) in [
            ("deepseek", "deepseek-v4-pro"),
            ("anthropic_official", "deepseek-v4-pro"),
            ("some_proxy", "z-ai/glm-5"),
            ("mimo", "mimo-v2.5-pro[128k]"),
            ("groq", "llama-3.3-70b"),
            ("unknown_provider", "unknown_model"),
        ] {
            assert_eq!(
                get_price(&conn, prov, model),
                table.lookup(prov, model).map(|m| (m.input, m.output)),
                "{prov}/{model}"
            );
        }
    }

    #[test]
    fn ensure_defaults_reports_inserted_rows() {
        let conn = setup_db();
        let first = ensure_defaults(&conn).unwrap();
        assert!(first > 0);
        assert_eq!(ensure_defaults(&conn).unwrap(), 0, "幂等:第二次不插入");
    }

    #[test]
    fn backfill_costs_only_fills_null_cost_rows_with_known_price() {
        let conn = setup_db();
        conn.execute_batch(
            "CREATE TABLE request_logs (id TEXT PRIMARY KEY, provider TEXT, model TEXT, source TEXT,
                input_tokens INTEGER, output_tokens INTEGER, cache_read_tokens INTEGER,
                cache_write_tokens INTEGER, cost REAL);
             INSERT INTO model_pricing (id, provider, model_pattern, input_price, output_price, is_custom, updated_at)
             VALUES ('p', 'x', 'priced', 2.0, 8.0, 0, '');
             INSERT INTO request_logs VALUES ('a', 'gw', 'priced', 'gateway', 1000, 500, NULL, NULL, NULL);
             INSERT INTO request_logs VALUES ('b', 'gw', 'priced', 'gateway', 1000, 500, NULL, NULL, 42.0);
             INSERT INTO request_logs VALUES ('c', 'gw', 'unpriced', 'gateway', 1000, 500, NULL, NULL, NULL);
             INSERT INTO request_logs VALUES ('d', 'gw', 'priced', 'gateway', NULL, NULL, NULL, NULL, NULL);",
        )
        .unwrap();
        let updated = backfill_costs(&conn).unwrap();
        assert_eq!(updated, 1);
        let cost = |id: &str| -> Option<f64> {
            conn.query_row("SELECT cost FROM request_logs WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert!((cost("a").unwrap() - 0.006).abs() < 1e-12);
        assert_eq!(cost("b"), Some(42.0));
        assert_eq!(cost("c"), None);
        assert_eq!(cost("d"), None);
        assert_eq!(backfill_costs(&conn).unwrap(), 0, "幂等");
    }

    fn backfill_db() -> Connection {
        let conn = setup_db();
        conn.execute_batch(
            "ALTER TABLE model_pricing ADD COLUMN cache_read_price REAL;
             ALTER TABLE model_pricing ADD COLUMN cache_write_price REAL;
             CREATE TABLE request_logs (id TEXT PRIMARY KEY, provider TEXT, model TEXT, source TEXT,
                input_tokens INTEGER, output_tokens INTEGER, cache_read_tokens INTEGER,
                cache_write_tokens INTEGER, cost REAL);
             INSERT INTO model_pricing (id, provider, model_pattern, input_price, output_price, is_custom, updated_at)
             VALUES ('p', 'x', 'priced', 2.0, 8.0, 0, '');",
        )
        .unwrap();
        conn
    }

    fn null_cost_count(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM request_logs WHERE cost IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// 旧实现(按 provider/model 分组整表 UPDATE)的 SQL 口径,用来比对新实现结果。
    fn legacy_sql_backfill(conn: &Connection) {
        let table = load_price_table(conn).unwrap();
        let pairs: Vec<(String, String)> = conn
            .prepare(
                "SELECT DISTINCT provider, model FROM request_logs
                 WHERE cost IS NULL AND (input_tokens IS NOT NULL OR output_tokens IS NOT NULL)
                   AND provider IS NOT NULL AND model IS NOT NULL",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (provider, model) in pairs {
            let Some(price) = table.lookup(&provider, &model) else {
                continue;
            };
            conn.execute(
                "UPDATE request_logs
                    SET cost = (COALESCE(input_tokens, 0) * ?1
                              + COALESCE(output_tokens, 0) * ?2
                              + CASE WHEN source = 'claude_session'
                                     THEN COALESCE(cache_read_tokens, 0) * ?3
                                        + COALESCE(cache_write_tokens, 0) * ?4
                                     ELSE 0 END) / 1000000.0
                  WHERE cost IS NULL AND provider = ?5 AND model = ?6
                    AND (input_tokens IS NOT NULL OR output_tokens IS NOT NULL)",
                params![
                    price.input,
                    price.output,
                    price.cache_read_price(),
                    price.cache_write_price(),
                    &provider,
                    &model
                ],
            )
            .unwrap();
        }
    }

    #[test]
    fn backfill_costs_matches_previous_sql_semantics() {
        let seed = "INSERT INTO model_pricing (id, provider, model_pattern, input_price, output_price, is_custom, updated_at, cache_read_price, cache_write_price)
                    VALUES ('c', 'anthropic', 'claude-x', 3.0, 15.0, 1, '', 0.3, NULL);
                    INSERT INTO request_logs VALUES ('g1', 'gw', 'priced', 'gateway', 1234, 567, 900, 80, NULL);
                    INSERT INTO request_logs VALUES ('g2', 'gw', 'priced', 'gateway', NULL, 10, NULL, NULL, NULL);
                    INSERT INTO request_logs VALUES ('c1', 'anthropic_official', 'claude-x', 'claude_session', 1000, 500, 10000, 2000, NULL);
                    INSERT INTO request_logs VALUES ('c2', 'anthropic_official', 'claude-x', 'claude_session', 7, NULL, NULL, 33, NULL);
                    INSERT INTO request_logs VALUES ('c3', 'anthropic_official', 'claude-x', 'claude_session', 1, 1, 1, 1, 9.5);
                    INSERT INTO request_logs VALUES ('x1', 'gw', 'priced[1m]', 'codex_session', 50, 60, 70, NULL, NULL);
                    INSERT INTO request_logs VALUES ('n1', NULL, 'priced', 'gateway', 50, 60, NULL, NULL, NULL);
                    INSERT INTO request_logs VALUES ('n2', 'gw', NULL, 'gateway', 50, 60, NULL, NULL, NULL);
                    INSERT INTO request_logs VALUES ('u1', 'gw', 'unpriced', 'gateway', 50, 60, NULL, NULL, NULL);";
        let legacy = backfill_db();
        legacy.execute_batch(seed).unwrap();
        migrate_legacy_custom_prices(&legacy).unwrap();
        legacy_sql_backfill(&legacy);
        let current = backfill_db();
        current.execute_batch(seed).unwrap();
        migrate_legacy_custom_prices(&current).unwrap();
        let updated = backfill_costs(&current).unwrap();
        assert_eq!(updated, 4);
        // 有意和旧实现不同:g1 用了缓存,又没记下输入含不含缓存。旧实现会漏算缓存费用,现在留空。
        let g1: Option<f64> = current
            .query_row("SELECT cost FROM request_logs WHERE id = 'g1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(g1, None);
        for db in [&legacy, &current] {
            db.execute("DELETE FROM request_logs WHERE id = 'g1'", [])
                .unwrap();
        }

        let dump = |c: &Connection| -> Vec<(String, Option<f64>)> {
            c.prepare("SELECT id, cost FROM request_logs ORDER BY id")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let (a, b) = (dump(&legacy), dump(&current));
        assert_eq!(a.len(), b.len());
        for ((id_a, cost_a), (id_b, cost_b)) in a.iter().zip(b.iter()) {
            assert_eq!(id_a, id_b);
            match (cost_a, cost_b) {
                (Some(x), Some(y)) => assert!(
                    (x - y).abs() <= 1e-15 * x.abs().max(1.0),
                    "{id_a}: {x} vs {y}"
                ),
                (None, None) => {}
                _ => panic!("{id_a}: {cost_a:?} vs {cost_b:?}"),
            }
        }
    }

    #[test]
    fn backfill_costs_commits_in_batches_and_keeps_progress_on_failure() {
        // 大库回填分批提交:中途失败时已提交批次保留,连接回到 autocommit,下次启动续跑。
        let conn = backfill_db();
        {
            let tx = conn.unchecked_transaction().unwrap();
            for i in 0..1201 {
                tx.execute(
                    "INSERT INTO request_logs VALUES (?1, 'gw', 'priced', 'gateway', 1000, 500, NULL, NULL, NULL)",
                    [format!("r{i:04}")],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }
        conn.execute_batch(
            "CREATE TRIGGER fail_one BEFORE UPDATE OF cost ON request_logs
             WHEN NEW.id = 'r0700'
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();

        assert!(backfill_costs(&conn).is_err());
        assert!(conn.is_autocommit(), "失败后不能遗留未结束的事务");
        assert_eq!(null_cost_count(&conn), 701, "第一批 500 行应已提交");

        conn.execute_batch("DROP TRIGGER fail_one;").unwrap();
        assert_eq!(backfill_costs(&conn).unwrap(), 701, "重试续跑剩余行");
        assert_eq!(null_cost_count(&conn), 0);
        assert_eq!(backfill_costs(&conn).unwrap(), 0, "幂等");
    }

    #[test]
    fn backfill_costs_rolls_back_when_commit_fails() {
        // 提交阶段失败(此处用延迟外键在 COMMIT 时触发)也必须回滚,
        // 否则池化连接一直挂着写事务、持有写锁。
        let conn = backfill_db();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE parent (id TEXT PRIMARY KEY);
             CREATE TABLE child (pid TEXT REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER orphan AFTER UPDATE OF cost ON request_logs
             BEGIN INSERT INTO child VALUES ('missing'); END;
             INSERT INTO request_logs VALUES ('a', 'gw', 'priced', 'gateway', 1000, 500, NULL, NULL, NULL);",
        )
        .unwrap();

        assert!(backfill_costs(&conn).is_err());
        assert!(conn.is_autocommit(), "提交失败后连接必须回到 autocommit");
        assert_eq!(null_cost_count(&conn), 1);
        conn.execute("INSERT INTO parent VALUES ('p')", [])
            .expect("后续写入应成功");
    }
}
