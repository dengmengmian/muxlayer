//! Health belongs to one applied router. Replacement detaches in-flight results.
//! Background work opens only synthetic connections, never retries user traffic.
use super::*;

#[derive(Clone, Copy)]
pub struct RecoveryOptions {
    pub fallback_direct: bool,
    pub auto_select: bool,
    pub interval_seconds: u32,
}

#[derive(Debug, Clone, Copy)]
pub enum Observation {
    Verified(u64),
    Failed(&'static str),
    Inconclusive(&'static str),
}

#[derive(Default)]
struct Health {
    checked_at: u64,
    down_since: Option<u64>,
    down: bool,
    failures: u8,
    successes: u8,
    latency: Option<u64>,
    success: Option<u64>,
    next: u64,
    reason: Option<&'static str>,
}

#[derive(Default)]
struct State {
    epoch: u64,
    nodes: BTreeMap<String, Health>,
    last_switch_ms: Option<u64>,
    last_failure: Option<&'static str>,
    last_node: Option<String>,
    last_tick: u64,
}

pub struct Recovery {
    options: RecoveryOptions,
    candidates: Vec<String>,
    default_ids: BTreeSet<String>,
    connectors: BTreeMap<String, Arc<dyn InboundOutbound>>,
    state: StdMutex<State>,
}

#[derive(Serialize, Debug, Clone)]
pub struct NodeHealth {
    pub down: bool,
    pub reason: Option<&'static str>,
    pub latency_ms: Option<u64>,
    pub checked_at_ms: u64,
}

#[derive(Serialize, Debug, Clone)]
pub struct RecoveryView {
    pub state: &'static str,
    pub node: Option<String>,
    pub candidates: usize,
    pub unavailable: usize,
    pub latency_ms: Option<u64>,
    pub fallback_direct: bool,
    pub reason: Option<&'static str>,
    pub last_success_ms: Option<u64>,
    pub last_switch_ms: Option<u64>,
    pub next_check_ms: Option<u64>,
}

impl Recovery {
    pub(super) fn new(router: &GatewayRouting, options: RecoveryOptions) -> Self {
        let target = &router.policy.default.target;
        let mut leaves = vec![];
        if router.policy.mode != GatewayMode::Direct {
            if let Some(id) = target.group_id.as_ref().or(target.outbound_id.as_ref()) {
                router.flatten_member(id, &mut leaves, 0);
            }
        }
        let mut seen = BTreeSet::new();
        let candidates: Vec<_> = leaves
            .into_iter()
            .filter_map(|leaf| match leaf {
                ResolvedExit::Outbound(id)
                    if router.outbounds.contains_key(&id) && seen.insert(id.clone()) =>
                {
                    Some(id)
                }
                _ => None,
            })
            .collect();
        let state = State {
            last_node: candidates.first().cloned(),
            nodes: candidates
                .iter()
                .map(|id| (id.clone(), Health::default()))
                .collect(),
            ..State::default()
        };
        Self {
            options,
            candidates,
            default_ids: seen,
            connectors: router.outbounds.clone(),
            state: StdMutex::new(state),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn health(&self, id: &str) -> MemberHealth {
        let state = self.lock();
        let h = state.nodes.get(id);
        MemberHealth {
            known: h.is_some_and(|h| h.down || h.success.is_some()),
            available: !h.is_some_and(|h| h.down),
            latency_ms: h.and_then(|h| h.latency),
        }
    }

    pub fn node_health(&self, id: &str) -> Option<NodeHealth> {
        let s = self.lock();
        let h = s.nodes.get(id)?;
        (h.checked_at != 0).then_some(NodeHealth {
            down: h.down,
            reason: h.reason,
            latency_ms: h.latency,
            checked_at_ms: h.checked_at,
        })
    }

    pub(super) fn watch(&self, id: &str) {
        let mut state = self.lock();
        if !state.nodes.contains_key(id) && self.connectors.contains_key(id) {
            state.nodes.insert(id.to_owned(), Health::default());
        }
    }

    pub(super) fn fallback(&self) -> bool {
        if !self.options.fallback_direct || self.candidates.is_empty() {
            return false;
        }
        let s = self.lock();
        self.candidates.iter().all(|id| s.nodes[id].down)
    }

    pub fn network_changed(&self) {
        let mut s = self.lock();
        s.epoch = s.epoch.wrapping_add(1);
        for h in s.nodes.values_mut() {
            *h = Health::default();
        }
        s.last_failure = None;
        s.last_node = self.candidates.first().cloned();
        s.last_switch_ms = None;
    }

    /// One active node plus a bounded number of backups. Retry failures before
    /// scanning additional candidates. Do not poll the whole catalog at rest.
    pub fn batch(&self, now: u64) -> (u64, Vec<RouteDecision>) {
        let mut s = self.lock();
        if s.last_tick > 0 && (now < s.last_tick || now - s.last_tick > 60_000) {
            drop(s);
            self.network_changed();
            s = self.lock();
        }
        s.last_tick = now;
        let mut due = Vec::new();
        let mut ready = 0;
        for id in &self.candidates {
            let h = &s.nodes[id];
            if !h.down && h.success.is_some() && h.failures == 0 {
                ready += 1;
            }
            if h.next <= now && (ready < 2 || h.next != 0) {
                due.push(id.clone());
            }
        }
        for (id, h) in &s.nodes {
            if h.next <= now && !self.default_ids.contains(id) {
                due.push(id.clone());
            }
        }
        due.retain(|id| {
            self.connectors
                .get(id)
                .is_some_and(|c| c.ready_for_background_probe())
        });
        due.sort_by_key(|id| {
            let h = &s.nodes[id];
            (h.next == 0 && h.failures == 0, h.next)
        });
        // Under prolonged outages reserve a slot for an untested candidate.
        if let Some(index) = due.iter().position(|id| s.nodes[id].next == 0) {
            if index >= 3 {
                due.swap(2, index);
            }
        }
        let routes = due
            .into_iter()
            .take(3)
            .filter_map(|id| {
                let connector = self.connectors.get(&id)?.clone();
                Some(RouteDecision {
                    rule: RuleRef {
                        id: "health".into(),
                        label: "Health".into(),
                    },
                    outbound: OutboundRef {
                        id,
                        label: String::new(),
                        kind: "probe".into(),
                    },
                    connector,
                    resolved_ips: vec![],
                })
            })
            .collect();
        (s.epoch, routes)
    }

    pub fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    pub fn record_manual_success(&self, epoch: u64, id: &str, ms: u64, now: u64) {
        self.record_result(epoch, id, Observation::Verified(ms), now, true);
    }

    pub fn record(&self, epoch: u64, id: &str, result: Observation, now: u64) {
        self.record_result(epoch, id, result, now, false);
    }

    fn record_result(&self, epoch: u64, id: &str, result: Observation, now: u64, manual: bool) {
        let mut state = self.lock();
        if epoch != state.epoch {
            return;
        }
        let Some(h) = state.nodes.get_mut(id) else {
            return;
        };
        if now < h.checked_at {
            return;
        }
        h.checked_at = now;
        let delay = match result {
            Observation::Verified(ms) => {
                h.failures = 0;
                h.successes = h.successes.saturating_add(1);
                h.success = Some(now);
                h.latency = Some(ms);
                if manual || h.successes >= 2 {
                    h.down = false;
                    h.down_since = None;
                }
                if h.down {
                    5000
                } else {
                    h.reason = None;
                    u64::from(self.options.interval_seconds.clamp(5, 60)) * 1000
                }
            }
            Observation::Failed(reason) => {
                h.successes = 0;
                h.failures = h.failures.saturating_add(1);
                h.reason = Some(reason);
                if h.failures >= 2 {
                    h.down = true;
                    h.down_since.get_or_insert(now);
                    h.latency = None;
                }
                5000u64 << h.failures.saturating_sub(1).min(5)
            }
            Observation::Inconclusive(reason) => {
                h.failures = 0;
                h.successes = 0;
                h.reason = Some(reason);
                15000
            }
        };
        h.next = now.saturating_add(delay);
        if let Observation::Failed(reason) = result {
            state.last_failure = Some(reason);
        }
    }

    pub fn view(&self, exit: Option<&str>) -> RecoveryView {
        let mut s = self.lock();
        let node = exit.filter(|id| *id != "direct");
        let unavailable = self
            .candidates
            .iter()
            .filter(|id| s.nodes[*id].down)
            .count();
        let all = unavailable > 0 && unavailable == self.candidates.len();
        if let Some(id) = node {
            if s.last_node
                .as_deref()
                .is_some_and(|last| last != id && s.nodes.get(last).is_some_and(|h| h.down))
            {
                s.last_switch_ms = s
                    .last_node
                    .as_ref()
                    .and_then(|last| s.nodes[last].down_since);
            }
            s.last_node = Some(id.to_owned());
        }
        let current = node.and_then(|id| s.nodes.get(id));
        let state = if all && exit == Some("direct") {
            "fallback"
        } else if exit.is_none() {
            "blocked"
        } else if node.is_none() {
            "direct"
        } else if current.is_some_and(|h| h.reason.is_some()) {
            "unverified"
        } else if current.is_none_or(|h| h.success.is_none()) {
            "checking"
        } else if unavailable > 0 && s.last_switch_ms.is_some() {
            "switched"
        } else if unavailable > 0 {
            "partial"
        } else {
            "healthy"
        };
        RecoveryView {
            state,
            node: node.map(String::from),
            candidates: self.candidates.len(),
            unavailable,
            latency_ms: current.and_then(|h| h.latency),
            fallback_direct: self.options.fallback_direct,
            reason: current.and_then(|h| h.reason).or(s.last_failure),
            last_success_ms: self
                .candidates
                .iter()
                .filter_map(|id| s.nodes[id].success)
                .max(),
            last_switch_ms: s.last_switch_ms,
            next_check_ms: self
                .candidates
                .iter()
                .map(|id| s.nodes[id].next)
                .filter(|n| *n != 0)
                .min(),
        }
    }
}
