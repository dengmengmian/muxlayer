//! 宠物调用模型的闸门。限速、退避、熔断和取消都在这里判定，前端定时器怎么触发都绕不过去。
//!
//! 两类调用：
//! - 主动（问候、播报、错误解读、搭话、记忆提取）：用户没有开口，全部规则都适用。
//! - 用户发起的聊天：不限速、不熔断，但和主动调用共用一个名额，并会先取消在途的主动调用。

use std::future::Future;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::{watch, Semaphore};

use crate::errors::{codes, AppError};

/// 两次主动调用至少隔这么久。
const MIN_INTERVAL: Duration = Duration::from_secs(30);
/// 第一次失败后等这么久，之后每次翻倍。
const BACKOFF_BASE: Duration = Duration::from_secs(60);
/// 连续失败这么多次就熔断。
const FAILURES_TO_OPEN: u32 = 3;
/// 熔断时长。到点放行一次试探，再失败就重新计时。
const OPEN_FOR: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PetProactiveState {
    Ready,
    Disabled,
    Hidden,
    Busy,
    RateLimited,
    BackingOff,
    CircuitOpen,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct PetProactiveStatus {
    pub state: PetProactiveState,
    pub consecutive_failures: u32,
    /// 多少秒后可以再试。只有限速、退避和熔断时有值。
    pub retry_after_secs: Option<u32>,
}

/// 调用那一刻的用户设置。
#[derive(Debug, Clone, Copy)]
pub struct PetPresence {
    pub proactive_enabled: bool,
    pub visible: bool,
}

#[derive(Default)]
struct Health {
    last_started: Option<Instant>,
    consecutive_failures: u32,
    blocked_until: Option<Instant>,
}

pub struct PetGate {
    slot: Semaphore,
    health: Mutex<Health>,
    /// 每取消一次加一。在途的主动调用看到变化就放弃。
    cancellations: watch::Sender<u64>,
}

pub fn shared() -> &'static PetGate {
    static GATE: OnceLock<PetGate> = OnceLock::new();
    GATE.get_or_init(PetGate::new)
}

impl PetGate {
    fn new() -> Self {
        Self {
            slot: Semaphore::new(1),
            health: Mutex::new(Health::default()),
            cancellations: watch::Sender::new(0),
        }
    }

    /// 取消在途的主动调用。主动调用从不排队，所以没有别的要清。
    pub fn cancel_proactive(&self) {
        self.cancellations.send_modify(|count| *count += 1);
    }

    /// 用户重新打开主动调用时，之前的失败不再算数。
    pub fn forget_failures(&self) {
        *self.health.lock().unwrap() = Health::default();
    }

    pub fn status(&self, presence: PetPresence, now: Instant) -> PetProactiveStatus {
        let health = self.health.lock().unwrap();
        let (state, wait) = self.judge(&health, presence, now);
        PetProactiveStatus {
            state,
            consecutive_failures: health.consecutive_failures,
            retry_after_secs: wait.map(whole_seconds),
        }
    }

    fn judge(
        &self,
        health: &Health,
        presence: PetPresence,
        now: Instant,
    ) -> (PetProactiveState, Option<Duration>) {
        if !presence.proactive_enabled {
            return (PetProactiveState::Disabled, None);
        }
        if !presence.visible {
            return (PetProactiveState::Hidden, None);
        }
        let remaining = |until: Instant| {
            until
                .checked_duration_since(now)
                .filter(|wait| !wait.is_zero())
        };
        if let Some(wait) = health.blocked_until.and_then(remaining) {
            let state = if health.consecutive_failures >= FAILURES_TO_OPEN {
                PetProactiveState::CircuitOpen
            } else {
                PetProactiveState::BackingOff
            };
            return (state, Some(wait));
        }
        if let Some(wait) = health
            .last_started
            .and_then(|started| remaining(started + MIN_INTERVAL))
        {
            return (PetProactiveState::RateLimited, Some(wait));
        }
        if self.slot.available_permits() == 0 {
            return (PetProactiveState::Busy, None);
        }
        (PetProactiveState::Ready, None)
    }

    /// 放行就执行 `request`，否则直接返回带错误码的拒绝，不发任何请求。
    ///
    /// `presence` 在登记取消之后才读取：设置先改、后取消，所以隐藏或关闭要么在这里被读到，
    /// 要么会取消掉刚开始的这一次，不会两头都漏。
    pub async fn proactive<T>(
        &self,
        presence: impl FnOnce() -> Result<PetPresence, AppError>,
        request: impl Future<Output = Result<T, AppError>>,
    ) -> Result<T, AppError> {
        let mut cancelled = self.cancellations.subscribe();
        let presence = presence()?;
        let _slot = {
            let now = Instant::now();
            let mut health = self.health.lock().unwrap();
            let (state, wait) = self.judge(&health, presence, now);
            if state != PetProactiveState::Ready {
                return Err(rejection(state, wait));
            }
            let slot = self
                .slot
                .try_acquire()
                .map_err(|_| rejection(PetProactiveState::Busy, None))?;
            health.last_started = Some(now);
            slot
        };
        let result = tokio::select! {
            biased;
            _ = cancelled.changed() => {
                return Err(AppError::new(
                    codes::PET_CANCELLED,
                    "The pet's own request was cancelled",
                ));
            }
            result = request => result,
        };
        self.record(result.is_ok(), Instant::now());
        result
    }

    /// 用户自己发的消息：取消在途的主动调用，等名额空出来就发。
    pub async fn user<T>(
        &self,
        request: impl Future<Output = Result<T, AppError>>,
    ) -> Result<T, AppError> {
        self.cancel_proactive();
        let _slot = self
            .slot
            .acquire()
            .await
            .map_err(|_| AppError::internal("Pet request slot is closed"))?;
        let result = request.await;
        self.record(result.is_ok(), Instant::now());
        result
    }

    fn record(&self, succeeded: bool, now: Instant) {
        let mut health = self.health.lock().unwrap();
        if succeeded {
            health.consecutive_failures = 0;
            health.blocked_until = None;
            return;
        }
        health.consecutive_failures = health.consecutive_failures.saturating_add(1);
        let wait = if health.consecutive_failures >= FAILURES_TO_OPEN {
            OPEN_FOR
        } else {
            BACKOFF_BASE * 2_u32.pow(health.consecutive_failures - 1)
        };
        health.blocked_until = Some(now + wait);
    }
}

fn whole_seconds(wait: Duration) -> u32 {
    wait.as_secs_f64().ceil() as u32
}

fn rejection(state: PetProactiveState, wait: Option<Duration>) -> AppError {
    let (code, message) = match state {
        PetProactiveState::Disabled => (
            codes::PET_PROACTIVE_DISABLED,
            "The pet is not allowed to call the model on its own",
        ),
        PetProactiveState::Hidden => (codes::PET_HIDDEN, "The pet is hidden"),
        PetProactiveState::RateLimited => (codes::PET_RATE_LIMITED, "The pet spoke too recently"),
        PetProactiveState::BackingOff => (
            codes::PET_BACKING_OFF,
            "The pet's last model call failed; waiting before the next one",
        ),
        PetProactiveState::CircuitOpen => (
            codes::PET_CIRCUIT_OPEN,
            "The pet's model calls keep failing and are paused",
        ),
        PetProactiveState::Busy | PetProactiveState::Ready => {
            (codes::PET_BUSY, "The pet is already waiting for a reply")
        }
    };
    let error = AppError::new(code, message);
    match wait {
        Some(wait) => error.with_detail(
            serde_json::json!({ "retry_after_secs": whole_seconds(wait) }).to_string(),
        ),
        None => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const ON: PetPresence = PetPresence {
        proactive_enabled: true,
        visible: true,
    };

    fn failed() -> Result<(), AppError> {
        Err(AppError::internal("provider down"))
    }

    /// 把闸门的时钟往前拨，等于真的过了这么久。
    fn advance(gate: &PetGate, by: Duration) {
        let mut health = gate.health.lock().unwrap();
        health.last_started = health.last_started.and_then(|at| at.checked_sub(by));
        health.blocked_until = health.blocked_until.and_then(|at| at.checked_sub(by));
    }

    /// 复现原来的故障：供应商一直报错，前端每 10 秒触发一次，共 2 分半。原来发出 16 次。
    #[tokio::test]
    async fn a_failing_provider_does_not_cause_a_request_storm() {
        let gate = PetGate::new();
        let sent = AtomicUsize::new(0);
        for _ in 0..16 {
            let _ = gate
                .proactive(|| Ok(ON), async {
                    sent.fetch_add(1, Ordering::SeqCst);
                    failed()
                })
                .await;
            advance(&gate, Duration::from_secs(10));
        }
        assert_eq!(sent.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn repeated_failures_back_off_then_open_the_circuit_then_allow_one_probe() {
        let gate = PetGate::new();
        for (wait, code) in [
            (60, codes::PET_BACKING_OFF),
            (120, codes::PET_BACKING_OFF),
            (1800, codes::PET_CIRCUIT_OPEN),
            (1800, codes::PET_CIRCUIT_OPEN),
        ] {
            let error = gate.proactive(|| Ok(ON), async { failed() }).await;
            assert_eq!(error.unwrap_err().message, "provider down");
            advance(&gate, Duration::from_secs(wait - 1));
            let rejected = gate
                .proactive(|| Ok(ON), async { Ok(()) })
                .await
                .unwrap_err();
            assert_eq!(rejected.code, code);
            assert_eq!(
                rejected.detail.as_deref(),
                Some(r#"{"retry_after_secs":1}"#)
            );
            advance(&gate, Duration::from_secs(1));
        }
        gate.proactive(|| Ok(ON), async { Ok(()) }).await.unwrap();
        let status = gate.status(ON, Instant::now());
        assert_eq!(status.consecutive_failures, 0);
        assert_eq!(status.state, PetProactiveState::RateLimited);
    }

    #[tokio::test]
    async fn only_one_request_runs_and_hiding_cancels_it() {
        let gate = Arc::new(PetGate::new());
        let (started, running) = tokio::sync::oneshot::channel();
        let first = tokio::spawn({
            let gate = gate.clone();
            async move {
                gate.proactive(|| Ok(ON), async {
                    let _ = started.send(());
                    std::future::pending::<Result<(), AppError>>().await
                })
                .await
            }
        });
        running.await.unwrap();
        advance(&gate, MIN_INTERVAL);
        let second = gate.proactive(|| Ok(ON), async { Ok(()) }).await;
        assert_eq!(second.unwrap_err().code, codes::PET_BUSY);

        gate.cancel_proactive();
        assert_eq!(first.await.unwrap().unwrap_err().code, codes::PET_CANCELLED);
        // 取消不是供应商的错，不计入失败；名额也已经让出来。
        let status = gate.status(ON, Instant::now());
        assert_eq!(status.state, PetProactiveState::Ready);
        assert_eq!(status.consecutive_failures, 0);
    }

    #[tokio::test]
    async fn hiding_while_a_request_is_being_admitted_still_stops_it() {
        let gate = PetGate::new();
        let result = gate
            .proactive(
                || {
                    // 读完设置之后、发出之前，用户点了隐藏。
                    gate.cancel_proactive();
                    Ok(ON)
                },
                async { panic!("must not be sent") as Result<(), AppError> },
            )
            .await;
        assert_eq!(result.unwrap_err().code, codes::PET_CANCELLED);
    }

    #[tokio::test]
    async fn a_hidden_or_silenced_pet_sends_nothing() {
        let gate = PetGate::new();
        for (presence, code) in [
            (
                PetPresence {
                    proactive_enabled: false,
                    ..ON
                },
                codes::PET_PROACTIVE_DISABLED,
            ),
            (
                PetPresence {
                    visible: false,
                    ..ON
                },
                codes::PET_HIDDEN,
            ),
        ] {
            let result = gate
                .proactive(|| Ok(presence), async {
                    panic!("must not be sent") as Result<(), AppError>
                })
                .await;
            assert_eq!(result.unwrap_err().code, code);
        }
    }

    #[tokio::test]
    async fn a_user_message_goes_first_and_is_never_blocked_by_the_breaker() {
        let gate = Arc::new(PetGate::new());
        let (started, running) = tokio::sync::oneshot::channel();
        let chatter = tokio::spawn({
            let gate = gate.clone();
            async move {
                gate.proactive(|| Ok(ON), async {
                    let _ = started.send(());
                    std::future::pending::<Result<(), AppError>>().await
                })
                .await
            }
        });
        running.await.unwrap();
        for _ in 0..FAILURES_TO_OPEN {
            let _ = gate.user(async { failed() }).await;
        }
        assert_eq!(
            chatter.await.unwrap().unwrap_err().code,
            codes::PET_CANCELLED
        );
        assert_eq!(
            gate.status(ON, Instant::now()).state,
            PetProactiveState::CircuitOpen
        );
        assert_eq!(gate.user(async { Ok("hi") }).await.unwrap(), "hi");
        assert_eq!(gate.status(ON, Instant::now()).consecutive_failures, 0);
    }
}
