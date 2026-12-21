type Kind = "offer" | "answer";

interface Outgoing {
  sequence: number;
  destination: string;
  kind: Kind;
  sdp: string;
}

interface Signal {
  sequence: number;
  source: string;
  kind: Kind;
  sdp: string;
}

export type VoiceOperation =
  | { kind: "create" }
  | { kind: "join"; room_id: string }
  | {
      kind: "exchange";
      room_id: string;
      participant_id: string;
      ack: number;
      outgoing: Outgoing | null;
    }
  | { kind: "leave"; room_id: string; participant_id: string };

interface Participant {
  id: string;
  device_id: string;
  display_name: string;
}

interface ActiveRoom {
  kind: "active";
  room_id: string;
  participant_id: string;
  lease_ms: number;
  participants: Participant[];
  signal: Signal | null;
  stun_url: string | null;
}

export type VoiceResponse = ActiveRoom | { kind: "left" };
export type VoiceRequest = (operation: VoiceOperation) => Promise<VoiceResponse>;

export interface VoiceView {
  roomId: string;
  muted: boolean;
  playbackBlocked: boolean;
  participants: Array<{
    id: string;
    name: string;
    local: boolean;
    state: RTCPeerConnectionState;
  }>;
}

interface Peer {
  pc: RTCPeerConnection;
  audio: HTMLAudioElement;
  playbackBlocked: boolean;
  restartAttempts: number;
}

const TICK_MS = 1_500;
const GATHER_MS = 3_000;
const TERMINAL_CODES = new Set([4103, 4115, 4118]);

function authorizationEnded(error: unknown) {
  return typeof error === "object" && error !== null && "code" in error
    && typeof error.code === "number" && TERMINAL_CODES.has(error.code);
}

function gather(pc: RTCPeerConnection): Promise<void> {
  if (pc.iceGatheringState === "complete") return Promise.resolve();
  return new Promise((resolve) => {
    const done = () => {
      window.clearTimeout(timeout);
      pc.removeEventListener("icegatheringstatechange", change);
      resolve();
    };
    const change = () => {
      if (pc.iceGatheringState === "complete") done();
    };
    const timeout = window.setTimeout(done, GATHER_MS);
    pc.addEventListener("icegatheringstatechange", change);
  });
}

export class VoiceMeeting {
  private readonly peers = new Map<string, Peer>();
  private readonly outgoing: Outgoing[] = [];
  private timer = 0;
  private leaseTimer = 0;
  private ack = 0;
  private sequence = 0;
  private closed = false;

  private constructor(
    private room: ActiveRoom,
    private readonly stream: MediaStream,
    private readonly request: VoiceRequest,
    private readonly update: (view: VoiceView) => void,
    private readonly ended: (reason: "lease" | "device") => void,
  ) {}

  static async start(
    operation: Extract<VoiceOperation, { kind: "create" | "join" }>,
    request: VoiceRequest,
    update: (view: VoiceView) => void,
    ended: (reason: "lease" | "device") => void,
    abort: AbortSignal,
  ): Promise<VoiceMeeting> {
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: { autoGainControl: true, echoCancellation: true, noiseSuppression: true },
      video: false,
    });
    let meeting: VoiceMeeting | undefined;
    try {
      abort.throwIfAborted();
      const started = performance.now();
      const result = await request(operation);
      if (result.kind !== "active") throw new Error("Voice room unavailable");
      meeting = new VoiceMeeting(result, stream, request, update, ended);
      abort.throwIfAborted();
      if (!meeting.renewLease(started)) throw new Error("Voice room admission expired");
      for (const track of stream.getAudioTracks()) {
        track.onended = () => meeting?.end("device");
      }
      meeting.reconcile();
      meeting.schedule();
      return meeting;
    } catch (error) {
      stream.getTracks().forEach((track) => track.stop());
      if (meeting) void meeting.leave();
      throw error;
    }
  }

  toggleMute() {
    for (const track of this.stream.getAudioTracks()) track.enabled = !track.enabled;
    this.emit();
  }

  async enablePlayback() {
    await Promise.all([...this.peers.values()].map((peer) => this.play(peer)));
  }

  async leave() {
    if (this.closed) return;
    this.close();
    await this.request({
      kind: "leave",
      room_id: this.room.room_id,
      participant_id: this.room.participant_id,
    }).catch(() => {});
  }

  private close() {
    this.closed = true;
    window.clearTimeout(this.timer);
    window.clearTimeout(this.leaseTimer);
    this.stream.getTracks().forEach((track) => track.stop());
    for (const peer of this.peers.values()) this.closePeer(peer);
    this.peers.clear();
  }

  private end(reason: "lease" | "device") {
    if (this.closed) return;
    void this.leave();
    this.ended(reason);
  }

  private renewLease(started: number) {
    const remaining = this.room.lease_ms - (performance.now() - started);
    if (remaining <= 0) return false;
    window.clearTimeout(this.leaseTimer);
    this.leaseTimer = window.setTimeout(() => this.end("lease"), remaining);
    return true;
  }

  private schedule() {
    if (!this.closed) this.timer = window.setTimeout(() => void this.exchange(), TICK_MS);
  }

  private async exchange() {
    const started = performance.now();
    const sending = this.outgoing[0];
    try {
      const result = await this.request({
        kind: "exchange",
        room_id: this.room.room_id,
        participant_id: this.room.participant_id,
        ack: this.ack,
        outgoing: sending ?? null,
      });
      if (this.closed) return;
      if (result.kind !== "active" || result.room_id !== this.room.room_id
        || result.participant_id !== this.room.participant_id) {
        this.end("lease");
        return;
      }
      this.room = result;
      if (!this.renewLease(started)) {
        this.end("lease");
        return;
      }
      if (sending) this.outgoing.shift();
      this.reconcile();
      if (result.signal && result.signal.sequence > this.ack) {
        this.ack = result.signal.sequence;
        const peer = this.peers.get(result.signal.source);
        if (peer) this.run(peer, this.accept(peer, result.signal));
      }
    } catch (error) {
      if (authorizationEnded(error)) this.end("lease");
      // Keep existing media only through the last confirmed membership lease.
      // Retries send the same outgoing sequence until the Controller confirms it.
    } finally {
      this.schedule();
    }
  }

  private reconcile() {
    const ids = new Set(this.room.participants.map(({ id }) => id));
    for (const [id, peer] of this.peers) {
      if (!ids.has(id)) {
        this.closePeer(peer);
        this.peers.delete(id);
      }
    }
    for (const { id } of this.room.participants) {
      if (id === this.room.participant_id || this.peers.has(id)) continue;
      const peer = this.createPeer(id);
      this.peers.set(id, peer);
      if (this.room.participant_id < id) this.run(peer, this.offer(peer, id));
    }
    this.emit();
  }

  private createPeer(id: string): Peer {
    const iceServers = this.room.stun_url ? [{ urls: this.room.stun_url }] : [];
    const pc = new RTCPeerConnection({ iceServers });
    const audio = new Audio();
    const peer = { pc, audio, playbackBlocked: false, restartAttempts: 0 };
    for (const track of this.stream.getAudioTracks()) pc.addTrack(track, this.stream);
    pc.ontrack = (event) => {
      if (event.track.kind !== "audio" || this.closed) return;
      audio.srcObject = new MediaStream([event.track]);
      void this.play(peer);
    };
    pc.onconnectionstatechange = () => {
      if (this.closed || this.peers.get(id) !== peer) return;
      if (pc.connectionState === "failed" && this.room.participant_id < id
        && peer.restartAttempts < 1 && pc.signalingState === "stable") {
        peer.restartAttempts += 1;
        this.run(peer, this.offer(peer, id, true));
      }
      this.emit();
    };
    return peer;
  }

  private async play(peer: Peer) {
    if (!peer.audio.srcObject) return;
    try {
      await peer.audio.play();
      peer.playbackBlocked = false;
    } catch {
      peer.playbackBlocked = true;
    }
    this.emit();
  }

  private closePeer(peer: Peer) {
    peer.pc.onconnectionstatechange = null;
    peer.pc.ontrack = null;
    peer.pc.close();
    peer.audio.pause();
    peer.audio.srcObject = null;
  }

  private run(peer: Peer, operation: Promise<void>) {
    void operation.catch(() => {
      this.closePeer(peer);
      this.emit();
    });
  }

  private async accept(peer: Peer, signal: Signal) {
    const shouldAnswer = signal.source < this.room.participant_id;
    if ((signal.kind === "offer") !== shouldAnswer) return;
    await peer.pc.setRemoteDescription({ type: signal.kind, sdp: signal.sdp });
    if (signal.kind === "offer") {
      await peer.pc.setLocalDescription(await peer.pc.createAnswer());
      await this.send(peer, signal.source, "answer");
    }
  }

  private async offer(peer: Peer, id: string, restart = false) {
    await peer.pc.setLocalDescription(await peer.pc.createOffer({ iceRestart: restart }));
    await this.send(peer, id, "offer");
  }

  private async send(peer: Peer, id: string, kind: Kind) {
    await gather(peer.pc);
    if (this.closed || this.peers.get(id) !== peer) return;
    const sdp = peer.pc.localDescription?.sdp;
    if (!sdp) throw new Error("Missing voice session description");
    this.outgoing.push({ sequence: ++this.sequence, destination: id, kind, sdp });
  }

  private emit() {
    if (this.closed) return;
    this.update({
      roomId: this.room.room_id,
      muted: this.stream.getAudioTracks().every((track) => !track.enabled),
      playbackBlocked: [...this.peers.values()].some((peer) => peer.playbackBlocked),
      participants: this.room.participants.map((participant) => ({
        id: participant.id,
        name: participant.display_name,
        local: participant.id === this.room.participant_id,
        state: this.peers.get(participant.id)?.pc.connectionState ?? "new",
      })),
    });
  }
}
