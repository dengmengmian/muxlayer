import { useCallback, useEffect, useRef, useState } from "react";
import { QRCodeSVG } from "qrcode.react";
import { api } from "./api";
import type { DesktopCopy } from "./desktopCopy";
import { formatCopy } from "./desktopCopy";
import type {
  DesktopSnapshot,
  JoinProgress,
  PersonalPairingCodeView,
  ShareProgressView,
  ShareService,
  ShareView,
} from "./types";
import { Badge, Modal, Toggle } from "./ui";

type Notify = (message: string, tone?: "ok" | "warn" | "danger") => void;

function cleanCode(value: string): string {
  return value
    .replace(/[\s-]/g, "")
    .toUpperCase();
}

export function Welcome(props: {
  ui: DesktopCopy;
  busy: boolean;
  error: string | null;
  onStart: (allowExit: boolean) => void;
  onJoin: (code: string) => void;
}) {
  const { ui } = props;
  const [allowExit, setAllowExit] = useState(true);
  const [code, setCode] = useState("");
  const [joinOpen, setJoinOpen] = useState(false);

  return (
    <div className="welcome">
      <div className="welcome-head">
        <span className="brand-mark">M</span>
        <h1>{ui.welcome.title}</h1>
        <p>{ui.welcome.subtitle}</p>
      </div>
      {props.error && (
        <div className="error-box" role="alert">
          {props.error}
        </div>
      )}
      <div className="welcome-grid">
        <section className="welcome-card primary">
          <span className="welcome-index">1</span>
          <h2>{ui.welcome.firstTitle}</h2>
          <p>{ui.welcome.firstBody}</p>
          <Toggle
            checked={allowExit}
            onChange={setAllowExit}
            label={ui.welcome.exitConsent}
            hint={ui.welcome.exitConsentHint}
          />
          <button
            type="button"
            className="button primary wide"
            disabled={props.busy}
            onClick={() => props.onStart(allowExit)}
          >
            {ui.welcome.start}
          </button>
        </section>
        <section className="welcome-card">
          <span className="welcome-index">2</span>
          <h2>{ui.welcome.secondTitle}</h2>
          <p>{ui.welcome.secondBody}</p>
          <label className="field">
            <span>{ui.welcome.codeLabel}</span>
            <input
              value={code}
              autoCapitalize="characters"
              autoCorrect="off"
              spellCheck={false}
              placeholder="XXXX-XXXX-XXXX"
              onChange={(event) => setCode(event.target.value)}
            />
            <small className="field-hint">{ui.welcome.codeWhere}</small>
          </label>
          <button
            type="button"
            className="button secondary wide"
            disabled={props.busy || cleanCode(code).length !== 12}
            onClick={() => setJoinOpen(true)}
          >
            {ui.welcome.continue}
          </button>
        </section>
      </div>
      <p className="welcome-note">{ui.welcome.systemNote}</p>
      {joinOpen && (
        <Modal
          title={ui.welcome.joinTitle}
          onClose={() => setJoinOpen(false)}
          footer={
            <>
              <button type="button" className="button ghost" onClick={() => setJoinOpen(false)}>
                {ui.common.cancel}
              </button>
              <button
                type="button"
                className="button primary"
                disabled={props.busy}
                onClick={() => {
                  setJoinOpen(false);
                  props.onJoin(cleanCode(code));
                }}
              >
                {ui.common.confirm}
              </button>
            </>
          }
        >
          <div className="stack">
            <p>{ui.welcome.joinBody}</p>
            <ul className="consent-list">
              {ui.welcome.joinItems.map((item) => (
                <li key={item}>{item}</li>
              ))}
            </ul>
            <p className="hint">{ui.welcome.permissionNote}</p>
            <p className="hint">{ui.welcome.systemNote}</p>
          </div>
        </Modal>
      )}
    </div>
  );
}

export function AddDeviceDialog(props: {
  snapshot: DesktopSnapshot;
  ui: DesktopCopy;
  notify: Notify;
  describeError: (error: unknown) => string;
  initialTab?: "personal" | "connect" | "share";
  onClose: () => void;
  onChanged: () => void;
}) {
  const [tab, setTab] = useState<"personal" | "connect" | "share">(props.initialTab ?? "personal");
  const { ui } = props;
  return (
    <Modal title={ui.pairing.title} onClose={props.onClose} wide>
      <div className="tab-row" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "personal"}
          className={tab === "personal" ? "tab active" : "tab"}
          onClick={() => setTab("personal")}
        >
          {ui.pairing.personalTab}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "connect"}
          className={tab === "connect" ? "tab active" : "tab"}
          onClick={() => setTab("connect")}
        >
          {ui.pairing.connectTab}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "share"}
          className={tab === "share" ? "tab active" : "tab"}
          onClick={() => setTab("share")}
        >
          {ui.pairing.shareTab}
        </button>
      </div>
      {tab === "personal" && (
        <PersonalPairingPanel
          snapshot={props.snapshot}
          ui={ui}
          notify={props.notify}
          describeError={props.describeError}
          onChanged={props.onChanged}
        />
      )}
      {tab === "connect" && (
        <FixedCodeConnect
          ui={ui}
          notify={props.notify}
          describeError={props.describeError}
          onChanged={props.onChanged}
        />
      )}
      {tab === "share" && (
        <ShareThisMacPanel
          snapshot={props.snapshot}
          ui={ui}
          notify={props.notify}
          describeError={props.describeError}
          onChanged={props.onChanged}
        />
      )}
    </Modal>
  );
}

export function PersonalPairingPanel(props: {
  snapshot: DesktopSnapshot;
  ui: DesktopCopy;
  notify: Notify;
  describeError: (error: unknown) => string;
  onChanged: () => void;
}) {
  const { snapshot, ui } = props;
  const personal = snapshot.networks.find((network) => network.network_id === snapshot.personal_network_id);
  const initialCount = snapshot.devices.filter((device) => !device.is_local).length;
  const [code, setCode] = useState<PersonalPairingCodeView | null>(null);
  const [allowExit, setAllowExit] = useState(snapshot.exit_provider_enabled);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [exitSupported, setExitSupported] = useState<boolean | null>(null);
  const [paired, setPaired] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const startCount = useRef(initialCount);
  const done = useRef(false);
  const latestPairing = useRef(snapshot.personal_pairing);
  const latestPeers = useRef(initialCount);

  useEffect(() => {
    latestPairing.current = snapshot.personal_pairing;
    latestPeers.current = snapshot.devices.filter((device) => !device.is_local).length;
  }, [snapshot.personal_pairing, snapshot.devices]);

  useEffect(() => {
    if (!code) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [code]);

  const remainingMs = code ? Math.max(0, code.expires_at_ms - now) : 0;
  const remainingLabel = `${Math.floor(remainingMs / 60_000)}:${String(
    Math.floor((remainingMs % 60_000) / 1000),
  ).padStart(2, "0")}`;

  useEffect(() => {
    if (!code || remainingMs > 0) return;
    void api.cancelPersonalPairing().catch(() => undefined);
    setCode(null);
    setError(ui.pairing.expired);
  }, [code, remainingMs, ui.pairing.expired]);

  useEffect(() => {
    if (!code) return;
    const timer = window.setTimeout(() => {
      if (!latestPairing.current) {
        if (latestPeers.current > startCount.current) {
          done.current = true;
          setPaired(true);
          setError(null);
          props.notify(ui.welcome.approved, "ok");
          props.onChanged();
        } else {
          setError(ui.pairing.expired);
        }
        setCode(null);
      }
    }, 3000);
    return () => window.clearTimeout(timer);
  }, [code, props.notify, props.onChanged, snapshot.personal_pairing, ui.pairing.expired, ui.welcome.approved]);

  useEffect(() => {
    if (!personal) return;
    let active = true;
    api
      .exitNodeView(personal.network_id)
      .then((view) => {
        if (active) setExitSupported(view.data_plane_supported);
      })
      .catch(() => {
        if (active) setExitSupported(false);
      });
    return () => {
      active = false;
    };
  }, [personal]);

  useEffect(() => {
    if (!code || done.current) return;
    const timer = window.setInterval(() => {
      void api
        .snapshot()
        .then((next) => {
          if (done.current) return;
          const peers = next.devices.filter((device) => !device.is_local).length;
          if (peers > startCount.current) {
            done.current = true;
            setPaired(true);
            setError(null);
            props.notify(ui.welcome.approved, "ok");
            props.onChanged();
            setCode(null);
          } else {
            props.onChanged();
          }
        })
        .catch(() => undefined);
    }, 1500);
    return () => window.clearInterval(timer);
  }, [code, props.notify, props.onChanged, ui.welcome.approved]);

  const generate = async () => {
    if (!personal) return;
    setBusy(true);
    setError(null);
    setPaired(false);
    try {
      const next = await api.beginPersonalPairing(personal.network_id, allowExit && exitSupported !== false);
      startCount.current = snapshot.devices.filter((device) => !device.is_local).length;
      done.current = false;
      setNow(Date.now());
      setCode(next);
    } catch (failure) {
      setError(props.describeError(failure));
    } finally {
      setBusy(false);
    }
  };

  if (!personal) {
    return (
      <div className="stack">
        <p>{ui.welcome.firstBody}</p>
        <button
          type="button"
          className="button primary"
          onClick={() => {
            void api
              .createPersonalGroup(false)
              .then(() => {
                props.notify(ui.welcome.approved, "ok");
                props.onChanged();
              })
              .catch((failure) => setError(props.describeError(failure)));
          }}
        >
          {ui.welcome.start}
        </button>
        {error && <div className="error-box">{error}</div>}
      </div>
    );
  }

  return (
    <div className="stack">
      <p>{ui.pairing.personalBody}</p>
      {paired && !code && (
        <div className="notice ok">
          <strong>{ui.pairing.pairedTitle}</strong>
          <p>{ui.pairing.pairedBody}</p>
        </div>
      )}
      {!code && (
        <>
          <Toggle
            checked={allowExit && exitSupported !== false}
            disabled={exitSupported === false}
            onChange={setAllowExit}
            label={ui.pairing.exitConsent}
            hint={
              exitSupported === false ? ui.pairing.exitUnsupported : ui.pairing.exitConsentHint
            }
          />
          <button type="button" className="button primary" disabled={busy} onClick={() => void generate()}>
            {busy ? ui.common.loading : ui.pairing.generate}
          </button>
        </>
      )}
      {code && (
        <div className="pairing-code">
          <div className="qr-box">
            <QRCodeSVG value={code.code} size={168} marginSize={2} />
          </div>
          <div className="pairing-code-text">
            <span>{ui.pairing.personalCodeLabel}</span>
            <strong className="mono">{code.code}</strong>
            <p>{ui.pairing.codeHint}</p>
            <div className="inline-actions">
              <button
                type="button"
                className="button secondary small"
                onClick={() => {
                  void navigator.clipboard.writeText(code.code);
                  props.notify(ui.common.copied, "ok");
                }}
              >
                {ui.pairing.copyCode}
              </button>
              <button
                type="button"
                className="button ghost small"
                onClick={() => {
                  void api.cancelPersonalPairing().catch(() => undefined);
                  setCode(null);
                }}
              >
                {ui.pairing.cancel}
              </button>
            </div>
            <Badge tone="warn">
              {formatCopy(ui.pairing.waitingRemaining, { time: remainingLabel })}
            </Badge>
          </div>
        </div>
      )}
      {error && <div className="error-box">{error}</div>}
    </div>
  );
}

export function FixedCodeConnect(props: {
  ui: DesktopCopy;
  notify: Notify;
  describeError: (error: unknown) => string;
  onChanged: () => void;
}) {
  const { ui } = props;
  const [code, setCode] = useState("");
  const [progress, setProgress] = useState<ShareProgressView | null>(null);
  const [status, setStatus] = useState<string>("pending");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const finished = useRef(false);

  useEffect(() => {
    if (!progress || finished.current) return;
    const timer = window.setInterval(() => {
      void api
        .shareStatus(progress.request_id)
        .then((next) => {
          if (finished.current) return;
          setStatus(next.status);
          if (next.status === "approved") {
            finished.current = true;
            props.notify(
              progress.purpose === "personal"
                ? ui.welcome.approved
                : ui.pairing.approved,
              "ok",
            );
            props.onChanged();
          } else if (next.status === "rejected") {
            finished.current = true;
            setError(next.reason ?? ui.pairing.rejected);
          }
        })
        .catch((failure) => {
          if (!finished.current) setError(props.describeError(failure));
        });
    }, 2000);
    return () => window.clearInterval(timer);
  }, [progress, props.describeError, props.notify, props.onChanged, ui.pairing.approved, ui.pairing.rejected, ui.welcome.approved]);

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      const next = await api.shareRequest(cleanCode(code));
      finished.current = false;
      setProgress(next);
      setStatus(next.status);
    } catch (failure) {
      setError(props.describeError(failure));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="stack">
      <p>{ui.pairing.fixedBody}</p>
      <label className="field">
        <span>{ui.pairing.fixedCode}</span>
        <input
          value={code}
          disabled={progress !== null}
          autoCapitalize="characters"
          autoCorrect="off"
          spellCheck={false}
          placeholder="XXXX-XXXX-XXXX"
          onChange={(event) => setCode(event.target.value)}
        />
      </label>
      {!progress && (
        <button
          type="button"
          className="button primary"
          disabled={busy || cleanCode(code).length !== 12}
          onClick={() => void submit()}
        >
          {ui.pairing.submit}
        </button>
      )}
      {progress && status === "pending" && (
        <div className="waiting-box">
          <strong>{formatCopy(ui.pairing.waitingOwner, { name: progress.owner_name })}</strong>
          <p className="hint">
            {progress.purpose === "personal"
              ? ui.pairing.personalAutoApprove
              : ui.pairing.fixedNeedsApproval}
          </p>
          <p className="mono">{progress.request_id}</p>
        </div>
      )}
      {progress && status === "approved" && (
        <div className="notice ok">
          {progress.purpose === "personal" ? ui.welcome.approved : ui.pairing.approved}
        </div>
      )}
      {error && <div className="error-box">{error}</div>}
    </div>
  );
}

export function ShareThisMacPanel(props: {
  snapshot: DesktopSnapshot;
  ui: DesktopCopy;
  notify: Notify;
  describeError: (error: unknown) => string;
  onChanged: () => void;
}) {
  const { snapshot, ui } = props;
  const [view, setView] = useState<ShareView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [approve, setApprove] = useState<{ requestId: string; name: string } | null>(null);
  const [services, setServices] = useState<ShareService[]>(["terminal"]);

  const load = useCallback(async () => {
    try {
      const next = await api.shareView();
      setView(next);
      setError(next.error ? props.describeError(next.error) : null);
    } catch (failure) {
      setError(props.describeError(failure));
    }
  }, [props.describeError]);

  useEffect(() => {
    void load();
    const timer = window.setInterval(() => void load(), 3000);
    return () => window.clearInterval(timer);
  }, [load]);

  const sharedByMe = snapshot.devices.filter(
    (device) => !device.is_local && device.shared_direction === "granted_by_me",
  );
  const pending = view?.pending ?? [];

  const run = async (action: () => Promise<unknown>, success?: string) => {
    setBusy(true);
    setError(null);
    try {
      await action();
      await load();
      props.onChanged();
      if (success) props.notify(success, "ok");
    } catch (failure) {
      setError(props.describeError(failure));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="stack">
      <p>{ui.pairing.shareBody}</p>
      {view?.code ? (
        <div className="pairing-code compact">
          <div className="pairing-code-text">
            <span>{ui.pairing.shareCodeLabel}</span>
            <strong className="mono">{view.code}</strong>
            <p>{ui.pairing.shareCodeHint}</p>
            <div className="inline-actions">
              <button
                type="button"
                className="button secondary small"
                onClick={() => {
                  if (!view.code) return;
                  void navigator.clipboard.writeText(view.code);
                  props.notify(ui.common.copied, "ok");
                }}
              >
                {ui.common.copy}
              </button>
              <button
                type="button"
                className="button ghost small"
                disabled={busy}
                onClick={() => void run(() => api.shareSetCode("shared"), ui.settings.saved)}
              >
                {ui.pairing.shareReset}
              </button>
            </div>
          </div>
        </div>
      ) : (
        <button
          type="button"
          className="button primary"
          disabled={busy}
          onClick={() => void run(() => api.shareSetCode("shared"), ui.settings.saved)}
        >
          {ui.pairing.shareGenerate}
        </button>
      )}

      <section className="share-section">
        <div className="detail-head">
          <strong>{ui.pairing.sharePending}</strong>
          <Badge tone={pending.length > 0 ? "warn" : "idle"}>{pending.length}</Badge>
        </div>
        {pending.length === 0 ? (
          <p className="muted">{ui.pairing.shareNoPending}</p>
        ) : (
          pending.map((request) => (
            <div className="share-row" key={request.request_id}>
              <div>
                <strong>{request.display_name}</strong>
                <small className="muted">
                  {request.purpose === "personal"
                    ? ui.pairing.purposePersonal
                    : ui.pairing.purposeShared}
                  {" · "}
                  {ui.pairing.statusPending}
                </small>
              </div>
              <div className="inline-actions">
                <button
                  type="button"
                  className="button primary small"
                  onClick={() => {
                    setServices(["terminal"]);
                    setApprove({ requestId: request.request_id, name: request.display_name });
                  }}
                >
                  {ui.pairing.shareApprove}
                </button>
                <button
                  type="button"
                  className="button ghost small"
                  disabled={busy}
                  onClick={() => void run(() => api.shareReject(request.request_id))}
                >
                  {ui.pairing.shareReject}
                </button>
              </div>
            </div>
          ))
        )}
      </section>

      <section className="share-section">
        <strong>{ui.pairing.shareTab}</strong>
        {sharedByMe.length === 0 ? (
          <p className="muted">{ui.pairing.shareNoDevices}</p>
        ) : (
          sharedByMe.map((device) => (
            <div className="share-row" key={device.device_id}>
              <div>
                <strong>{device.display_name}</strong>
                <div className="service-tags">
                  {device.shared_services.map((service) => (
                    <span key={service} className="service-tag">
                      {(ui.pairing.shareServices as Record<string, string>)[service] ?? service}
                    </span>
                  ))}
                </div>
              </div>
              <button
                type="button"
                className="button danger small"
                disabled={busy}
                onClick={() => {
                  if (!window.confirm(ui.pairing.shareRevokeConfirm)) return;
                  void run(() => api.shareRevoke(device.device_id), ui.pairing.shareRevoke);
                }}
              >
                {ui.pairing.shareRevoke}
              </button>
            </div>
          ))
        )}
      </section>
      {error && <div className="error-box">{error}</div>}

      {approve && (
        <Modal
          title={ui.pairing.shareApproveTitle}
          subtitle={approve.name}
          onClose={() => setApprove(null)}
          footer={
            <>
              <button type="button" className="button ghost" onClick={() => setApprove(null)}>
                {ui.common.cancel}
              </button>
              <button
                type="button"
                className="button primary"
                disabled={busy || services.length === 0}
                onClick={() => {
                  const target = approve;
                  setApprove(null);
                  void run(
                    () => api.shareApprove(target.requestId, services),
                    ui.pairing.shareApprove,
                  );
                }}
              >
                {ui.pairing.shareApprove}
              </button>
            </>
          }
        >
          <div className="stack">
            <p>{ui.pairing.shareApproveBody}</p>
            {(["terminal", "files", "desktop", "exit"] as ShareService[]).map((service) => (
              <Toggle
                key={service}
                checked={services.includes(service)}
                onChange={(value) =>
                  setServices((current) =>
                    value ? [...current, service] : current.filter((item) => item !== service),
                  )
                }
                label={(ui.pairing.shareServices as Record<string, string>)[service] ?? service}
              />
            ))}
            <p className="hint">{ui.pairing.shareExitNote}</p>
          </div>
        </Modal>
      )}
    </div>
  );
}

export function JoinPersonalProgress(props: {
  ui: DesktopCopy;
  progress: JoinProgress | null;
  error: string | null;
  onClose: () => void;
  onRetry: () => void;
}) {
  const { ui } = props;
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    setSlow(false);
    if (props.error || props.progress?.status === "approved") return;
    const timer = window.setTimeout(() => setSlow(true), 20_000);
    return () => window.clearTimeout(timer);
  }, [props.error, props.progress?.pending_id, props.progress?.status]);
  const approved = props.progress?.status === "approved";
  const waiting = !approved && !props.error;
  return (
    <Modal
      title={ui.welcome.secondTitle}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" className="button ghost" onClick={props.onClose}>
            {ui.common.close}
          </button>
          {props.error && (
            <button type="button" className="button primary" onClick={props.onRetry}>
              {ui.common.retry}
            </button>
          )}
        </>
      }
    >
      <div className="stack">
        {waiting && (
          <div className="waiting-box">
            <strong>{ui.welcome.waiting}</strong>
            {props.progress?.network_name && (
              <p>{formatCopy(ui.welcome.waitingDetail, { name: props.progress.network_name })}</p>
            )}
            {slow && <p className="hint">{ui.welcome.waitingSlow}</p>}
            {props.progress?.pending_id && <p className="mono">{props.progress.pending_id}</p>}
          </div>
        )}
        {approved && <div className="notice ok">{ui.welcome.approved}</div>}
        {props.error && <div className="error-box">{props.error}</div>}
      </div>
    </Modal>
  );
}
