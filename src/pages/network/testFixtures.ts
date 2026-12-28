import type {
  AiCorrelationView,
  AppsView,
  CoexistenceView,
  DnsLookupResult,
  DnsStateView,
  GatewayStatus,
  HttpsDebugView,
  HttpRequestView,
  ModuleSetView,
  NativeConfig,
  NetworkOverview,
  ProcessPageView,
  Profile,
  ProxyCenterView,
  SystemProxyStatus,
  TakeoverView,
  TransparentCenterView,
  TunCenterView,
  UnifiedConnectionsView,
} from "@/types/network";

export function profile(over: Partial<Profile> = {}): Profile {
  return {
    id: "profile_default",
    name: "Default",
    created_at_ms: 1,
    updated_at_ms: 1,
    revision: 3,
    nodes: [
      {
        id: "node_tokyo",
        label: "Tokyo",
        protocol: "trojan",
        host: "jp.example.com",
        port: 443,
        method: null,
        secret_ref: "secret_ref_1",
        tls_sni: "jp.example.com",
        credential_fingerprint: "fp1",
        enabled: true,
        favorite: false,
        tags: [],
        subscription_id: null,
        source: "manual",
        created_at_ms: 1,
        updated_at_ms: 1,
      },
      {
        id: "node_local",
        label: "Local SOCKS",
        protocol: "socks5",
        host: "127.0.0.1",
        port: 1080,
        method: null,
        secret_ref: null,
        tls_sni: null,
        credential_fingerprint: null,
        enabled: true,
        favorite: false,
        tags: [],
        subscription_id: null,
        source: "manual",
        created_at_ms: 1,
        updated_at_ms: 1,
      },
    ],
    groups: [
      {
        id: "group_auto",
        name: "Auto",
        group_type: "url_test",
        members: ["node_tokyo", "node_local"],
        selected: null,
        interval_seconds: 300,
        timeout_ms: 4000,
        tolerance_ms: 50,
        cooldown_seconds: 60,
        enabled: true,
      },
    ],
    rules: [
      {
        id: "rule_1",
        kind: "domain_suffix",
        value: "example.com",
        target: { kind: "outbound", id: "node_tokyo" },
        enabled: true,
      },
    ],
    rule_sets: [],
    app_policies: [
      {
        id: "app_1",
        identity_key: "bundle:com.example.browser",
        label: "Browser",
        mode: "fixed",
        target: { kind: "outbound", id: "node_tokyo" },
        rules: [],
        route_after_rules: null,
        upload_limit_kbps: 512,
        download_limit_kbps: 2048,
        max_connections: 32,
        quota_bytes: 100 * 1024 * 1024,
        quota_period: "daily",
        enabled: true,
        created_at_ms: 1,
        updated_at_ms: 1,
      },
    ],
    dns: {
      default_route: { kind: "system" },
      servers: [
        {
          id: "dns_cloudflare",
          name: "Cloudflare",
          protocol: "doh",
          address: "https://1.1.1.1/dns-query",
          via: null,
        },
      ],
      split: [],
      cache: true,
      cache_ttl_seconds: 600,
      ipv4: true,
      ipv6: true,
      leak_policy: "fail_closed",
      fake_ip: false,
    },
    inbound: {
      mixed_port: 7890,
      allow_lan: false,
      lan_auth_ref: null,
      system_proxy: false,
      auto_connect: false,
      tun_enabled: false,
      transparent_enabled: false,
    },
    capture: {
      mitm_enabled: false,
      authorized_hosts: ["api.example.com"],
      excluded_hosts: [],
      max_records: 500,
      max_body_bytes: 65536,
    },
    runtime: {
      mode: "rule",
      default_target: { kind: "group", id: "group_auto" },
      probe_target: "www.gstatic.com:80",
      probe_interval_seconds: 300,
    },
    subscriptions: [],
    ai_routing: { enabled: true, providers: [], agents: [] },
    import_issues: [],
    ...over,
  };
}

export function config(prof: Profile = profile()): NativeConfig {
  return { version: 1, profiles: [prof], active_profile: prof.id };
}

export function gateway(over: Partial<GatewayStatus> = {}): GatewayStatus {
  return {
    state: "disabled",
    detail: "未启动",
    listen: null,
    generation: 0,
    selected: null,
    error: null,
    updated_at_ms: 1,
    ...over,
  };
}

export function systemProxy(
  over: Partial<SystemProxyStatus> = {}
): SystemProxyStatus {
  return {
    supported: true,
    state: "disabled",
    owned: false,
    pending_restore: false,
    recovery_pending: false,
    service: "Wi-Fi",
    target: null,
    endpoints: [],
    pac_enabled: false,
    auto_discovery_enabled: false,
    detail: "系统代理未启用",
    error: null,
    ...over,
  };
}

export function overview(over: Partial<NetworkOverview> = {}): NetworkOverview {
  return {
    profile_id: "profile_default",
    profile_name: "Default",
    revision: 3,
    mode: "rule",
    default_target_label: "Auto",
    gateway: gateway({
      state: "running",
      detail: "运行中",
      listen: "127.0.0.1:5353",
    }),
    connections: {
      active: 2,
      total_connections: 10,
      failed_connections: 1,
      upload_bytes: 1024,
      download_bytes: 4096,
      upload_bytes_per_sec: 512,
      download_bytes_per_sec: 2048,
    },
    system_proxy: systemProxy(),
    app_ingress_count: 1,
    app_ingress_active: 1,
    observed_connections: 7,
    observed_processes: 42,
    upload_bytes_per_sec: 512,
    download_bytes_per_sec: 2048,
    blocking_issues: [],
    warning_count: 0,
    probe_target: "www.gstatic.com:80",
    dns_cache_entries: 5,
    ...over,
  };
}

export function proxyCenter(
  prof: Profile = profile(),
  over: Partial<ProxyCenterView> = {}
): ProxyCenterView {
  return {
    profile_id: prof.id,
    profile_name: prof.name,
    revision: prof.revision,
    mode: prof.runtime.mode,
    default_target: prof.runtime.default_target,
    default_target_label: "Auto",
    nodes: prof.nodes.map((node) => ({
      id: node.id,
      label: node.label,
      protocol: node.protocol,
      host: node.host,
      port: node.port,
      method: node.method,
      tls_sni: node.tls_sni,
      enabled: node.enabled,
      favorite: node.favorite,
      tags: node.tags,
      subscription_id: node.subscription_id,
      source: node.source,
      has_secret: Boolean(node.secret_ref),
      gateway_id: `out_${node.id}`,
      probe:
        node.id === "node_tokyo"
          ? {
              outbound_id: "out_node_tokyo",
              kind: "trojan",
              target: "www.gstatic.com:80",
              available: true,
              handshake: "ok",
              tcp: true,
              latency_ms: 88,
              detail: "ok",
              checked_at_ms: 10,
            }
          : null,
    })),
    groups: prof.groups,
    subscriptions: [],
    app_ingresses: [
      {
        id: "app_1",
        app_key: "bundle:com.example.browser",
        label: "Browser",
        listen: "127.0.0.1:40001",
        accepted: 2,
        rejected: 0,
        active: 1,
        max_connections: 32,
        upload_limit_bps: 524288,
        download_limit_bps: 2097152,
      },
    ],
    gateway: gateway({ state: "running", listen: "127.0.0.1:5353" }),
    system_proxy: systemProxy(),
    probe_target: "www.gstatic.com:80",
    probe_interval_seconds: 300,
    import_issues: [],
    blocking_issues: [],
    last_probe_at_ms: 10,
    ...over,
  };
}

export function appsView(over: Partial<AppsView> = {}): AppsView {
  return {
    profile_id: "profile_default",
    policies: [
      {
        id: "app_1",
        identity_key: "bundle:com.example.browser",
        label: "Browser",
        mode: "fixed",
        target_label: "Tokyo",
        enabled: true,
        status: "active",
        listen: "127.0.0.1:40001",
        planned_listen: "127.0.0.1:40001",
        accepted: 2,
        active_connections: 1,
        upload_limit_kbps: 512,
        download_limit_kbps: 2048,
        max_connections: 32,
        quota: {
          quota_bytes: 100 * 1024 * 1024,
          period: "daily",
          used_bytes: 10 * 1024 * 1024,
          period_start_ms: 1,
          exceeded: false,
        },
        launch_env: "export HTTP_PROXY=http://127.0.0.1:40001",
        rules: [],
        route_after_rules_label: null,
        last_connection: {
          id: 9,
          status: "active",
          protocol: "https",
          target_host: "api.example.com",
          target_port: 443,
          rule_label: "DOMAIN-SUFFIX example.com",
          outbound_label: "Tokyo",
          outbound_kind: "trojan",
          app_name: "Browser",
          upload_bytes: 100,
          download_bytes: 200,
          started_at_ms: 2,
          ended_at_ms: null,
          duration_ms: 1000,
          failure_category: null,
          failure_message: null,
          disconnectable: true,
        },
        last_success: {
          id: 9,
          status: "active",
          protocol: "https",
          target_host: "api.example.com",
          target_port: 443,
          rule_label: "DOMAIN-SUFFIX example.com",
          outbound_label: "Tokyo",
          outbound_kind: "trojan",
          app_name: "Browser",
          upload_bytes: 100,
          download_bytes: 200,
          started_at_ms: 2,
          ended_at_ms: null,
          duration_ms: 1000,
          failure_category: null,
          failure_message: null,
          disconnectable: true,
        },
        created_at_ms: 1,
        updated_at_ms: 1,
      },
    ],
    observed_apps: [
      {
        app_key: "bundle:com.example.safari",
        label: "Safari",
        active_connections: 2,
        connections: 3,
        upload_bytes: 100,
        download_bytes: 200,
        pids: [4321],
        controllable: false,
      },
    ],
    coverage: {
      source: "netstat+nettop",
      process_count: 100,
      connection_count: 20,
      active_processes_with_traffic: 2,
      limitations: ["系统套接字枚举不提供域名归属"],
    },
    ...over,
  };
}

export function connectionsView(
  over: Partial<UnifiedConnectionsView> = {}
): UnifiedConnectionsView {
  return {
    gateway: {
      stats: {
        active: 1,
        total_connections: 4,
        failed_connections: 0,
        upload_bytes: 100,
        download_bytes: 200,
        upload_bytes_per_sec: 10,
        download_bytes_per_sec: 20,
      },
      connections: [
        {
          id: 9,
          status: "active",
          protocol: "https",
          network: "tcp",
          target_host: "api.example.com",
          target_port: 443,
          resolved_ips: [],
          source_ip: "127.0.0.1",
          source_port: 50000,
          app_name: "Browser",
          ingress: "app:bundle:com.example.browser",
          app_policy_id: "app_1",
          app_policy_label: "Browser",
          app_key: "bundle:com.example.browser",
          rule_id: "rule_1",
          rule_label: "DOMAIN-SUFFIX example.com",
          outbound_id: "out_node_tokyo",
          outbound_label: "Tokyo",
          outbound_kind: "trojan",
          upload_bytes: 100,
          download_bytes: 200,
          started_at_ms: 1,
          updated_at_ms: 2,
          ended_at_ms: null,
          duration_ms: 1000,
          detail: null,
          failure: null,
          disconnectable: true,
        },
      ],
      failures: [],
      sampled_at_ms: 5,
      limitations: ["网关只记录经过入口的流量"],
    },
    system: {
      connections: [
        {
          id: "sys_1",
          origin: "system",
          transport: "tcp",
          family: "ipv4",
          local_addr: "192.168.1.2",
          local_port: 51000,
          remote_addr: "93.184.216.34",
          remote_port: 443,
          pid: 4321,
          process_name: "Safari",
          app_key: "bundle:com.example.safari",
          app_label: "Safari",
          domain: null,
          domain_evidence: "unknown",
          state: "ESTABLISHED",
          interface: "en0",
          ingress: "system",
          rule_id: null,
          rule_label: null,
          outbound_id: null,
          outbound_label: null,
          outbound_kind: null,
          upload_bytes: 1000,
          download_bytes: 2000,
          started_at_ms: 1,
          observed_at_ms: 3,
          failure: null,
          controllable: false,
          control_reason: "仅系统观测",
          exit_verified: false,
          exit_label: null,
        },
      ],
      traffic: [],
      coverage: {
        source: "netstat+nettop",
        process_count: 100,
        connection_count: 1,
        active_processes_with_traffic: 1,
        limitations: ["系统套接字枚举不提供域名归属"],
      },
      sampled_at_ms: 3,
    },
    sampled_at_ms: 5,
    limitations: ["系统观测与网关追踪独立"],
    ...over,
  };
}

export function processesView(
  over: Partial<ProcessPageView> = {}
): ProcessPageView {
  return {
    inventory: {
      processes: [
        {
          pid: 4321,
          ppid: 1,
          uid: 501,
          user: "mengmian",
          name: "Safari",
          executable: "/Applications/Safari.app/Contents/MacOS/Safari",
          command_redacted: "Safari --password [REDACTED]",
          status: "S",
          cpu_percent: 1.5,
          memory_bytes: 1024 * 1024 * 100,
          started_at_text: "Mon Dec 21 10:00:00 2026",
          started_at_ms: 1,
          elapsed_seconds: 100,
          is_self: false,
          killable: true,
          protected_reason: null,
        },
        {
          pid: 1,
          ppid: 0,
          uid: 0,
          user: "root",
          name: "launchd",
          executable: "/sbin/launchd",
          command_redacted: "/sbin/launchd",
          status: "Ss",
          cpu_percent: 0,
          memory_bytes: 1024 * 1024,
          started_at_text: "Mon Dec 21 09:00:00 2026",
          started_at_ms: 0,
          elapsed_seconds: 3700,
          is_self: false,
          killable: false,
          protected_reason: "系统关键进程",
        },
      ],
      total: 2,
      sampled_at_ms: 3,
      self_uid: 501,
      limitations: [],
    },
    traffic: [
      {
        pid: 4321,
        name: "Safari",
        upload_bytes: 100,
        download_bytes: 200,
        upload_bytes_per_sec: 100,
        download_bytes_per_sec: 200,
        upload_total: 1000,
        download_total: 2000,
      },
    ],
    connection_counts: { "4321": 2 },
    app_keys: { "4321": "bundle:com.example.safari" },
    app_labels: { "4321": "Safari" },
    sampled_at_ms: 3,
    limitations: ["进程流量来自 nettop 采样"],
    ...over,
  };
}

export function dnsState(over: Partial<DnsStateView> = {}): DnsStateView {
  const prof = profile();
  return {
    config: prof.dns,
    cache_entries: 5,
    cache_hits: 3,
    cache_misses: 2,
    queries: 6,
    ingress: {
      queries: 0,
      fake_answers: 0,
      direct_answers: 0,
      forwarded: 0,
      rejected: 0,
      failures: 0,
      fake_entries: 0,
      evidence_entries: 0,
    },
    recent: [],
    ...over,
  };
}

export function dnsLookup(
  over: Partial<DnsLookupResult> = {}
): DnsLookupResult {
  return {
    host: "example.com",
    addresses: ["93.184.216.34"],
    source: "dns_cloudflare",
    cached: false,
    duration_ms: 12,
    ...over,
  };
}

export function httpsDebug(over: Partial<HttpsDebugView> = {}): HttpsDebugView {
  return {
    settings: {
      enabled: false,
      authorized_hosts: ["api.example.com"],
      max_body_bytes: 65536,
    },
    ca_present: true,
    ca_fingerprint: "AA:BB:CC",
    ca_created_at_ms: 1,
    ca_cert_pem: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
    captured_requests: 1,
    dropped_requests: 0,
    limitations: ["仅 HTTP/1.1"],
    ...over,
  };
}

export function httpRequest(
  over: Partial<HttpRequestView> = {}
): HttpRequestView {
  return {
    id: 1,
    connection_id: 9,
    method: "GET",
    url: "https://api.example.com/v1",
    host: "api.example.com",
    status: 200,
    duration_ms: 120,
    started_at_ms: 1,
    rule_label: "DOMAIN api.example.com",
    outbound_label: "Tokyo",
    modules: [],
    request_headers: [{ name: "Authorization", value: "[REDACTED]" }],
    response_headers: [{ name: "Content-Type", value: "application/json" }],
    request_body: null,
    response_body: '{"ok":true}',
    request_body_truncated: false,
    body_redacted: true,
    notes: ["请求头中的敏感值已脱敏"],
    scripts: [],
    failure: null,
    failure_kind: null,
    ...over,
  };
}

export function moduleView(over: Partial<ModuleSetView> = {}): ModuleSetView {
  return {
    modules: [
      {
        id: "m-demo",
        name: "Demo",
        enabled: false,
        active: false,
        hosts: ["api.example.com"],
        rules: 1,
        scripts: 1,
        unsupported: 0,
        external_resources: [],
        effective: ["header_rewrite"],
        preview_only: ["js_script"],
        rule_status: "preview",
        header_status: "effective",
        error: null,
      },
    ],
    active: 0,
    ...over,
  };
}

export function aiView(
  over: Partial<AiCorrelationView> = {}
): AiCorrelationView {
  return {
    enabled: true,
    ai_ingress_active: true,
    shim_url: "http://127.0.0.1:41000",
    in_flight: [],
    correlations: [
      {
        request_id: "req_1",
        client: "openai",
        route: "chat",
        provider_id: "p1",
        provider_name: "Example AI",
        provider_hosts: ["api.example.com"],
        started_at_ms: 1,
        ended_at_ms: 2,
        connections: [
          {
            connection_id: 9,
            target_host: "api.example.com",
            target_port: 443,
            outbound_id: "out_node_tokyo",
            outbound_label: "Tokyo",
            outbound_kind: "trojan",
            rule_id: "rule_ai",
            rule_label: "DOMAIN api.example.com",
            upload_bytes: 100,
            download_bytes: 200,
            status: "closed",
            active: false,
          },
        ],
        gateway_controlled: true,
        local_bypass: false,
        evidence: "api.example.com",
        note: "时间窗内匹配到 AI 入口连接",
      },
    ],
    limitations: ["仅基于目标域名与时间窗关联"],
    ...over,
  };
}

export function transparentCenter(
  over: Partial<TransparentCenterView> = {}
): TransparentCenterView {
  return {
    service: {
      platform_supported: true,
      enabled: false,
      bridge_running: false,
      gateway_ready: false,
      socket_path: null,
      protocol_version: 1,
      peer_requirement_configured: true,
      connected_clients: 0,
      detail: null,
      bridge: null,
      ...(over.service ?? {}),
    },
    host: {
      ok: true,
      embedded: false,
      host_entitlement: false,
      activation_state: "unknown",
      configured: false,
      enabled: false,
      connection_state: "unconfigured",
      ...(over.host ?? {}),
    },
    ...(over.stop_warning !== undefined
      ? { stop_warning: over.stop_warning }
      : {}),
  };
}

export function tunCenter(over: Partial<TunCenterView> = {}): TunCenterView {
  return {
    service: {
      platform_supported: true,
      enabled: false,
      bridge_running: false,
      gateway_ready: false,
      socket_path: null,
      token_path: null,
      protocol_version: 1,
      connected_clients: 0,
      mode_state: "disconnected",
      mode_detail: null,
      detail: null,
      bridge: null,
      ...(over.service ?? {}),
    },
    host: {
      ok: true,
      provider: "packet_tunnel",
      embedded: false,
      host_entitlement: false,
      system_extension_install_entitlement: false,
      activation_state: "unknown",
      configured: false,
      enabled: false,
      connection_state: "unconfigured",
      ...(over.host ?? {}),
    },
    host_transitional: over.host_transitional ?? false,
  };
}

export function coexistenceView(
  over: Partial<CoexistenceView> = {}
): CoexistenceView {
  return {
    strategy: "auto",
    classification: "no_conflict",
    detail: null,
    summary: "路由协调通过",
    observed_at_ms: 1,
    inventory_generation: 1,
    capture_routes: ["0.0.0.0/1", "128.0.0.0/1"],
    physical_egress: [{ family: "v4", interface: "en1", gateway: "10.9.9.1" }],
    preserved_routes: [
      {
        interface: "en1",
        family: "v4",
        destination: "10.9.9.0/24",
        owner: "system",
        ownership_confidence: "confirmed",
        provider_hint: null,
        scenario: "lan_private_preserved",
        reason: "physical route",
      },
      {
        interface: "utun6",
        family: "v4",
        destination: "100.100.100.100/32",
        owner: "third_party",
        ownership_confidence: "inferred",
        provider_hint: "Office Link",
        scenario: "enterprise_split_vpn_preserved",
        reason: "split route",
      },
    ],
    interfaces: [
      {
        name: "utun6",
        role: "tunnel_like",
        up: true,
        running: true,
        mtu: 1280,
        addresses: ["100.122.109.61/32"],
        owner: "third_party",
        ownership_confidence: "confirmed",
        provider_hint: "Office Link",
        has_traffic_address: true,
      },
    ],
    detected_vpns: [
      {
        id: "office-service",
        name: "Office Link",
        installed: true,
        running: true,
        pids: [],
        notes: [],
      },
    ],
    local_proxies: [
      {
        process: "local-proxy",
        pid: 1,
        address: "127.0.0.1:7898",
        loopback: true,
      },
    ],
    preserved_dns: [
      { suffix: "lan", servers: ["223.5.5.5"], interface: "en1" },
    ],
    dns_resolvers: [
      {
        id: "1",
        domains: ["lan"],
        nameservers: ["223.5.5.5"],
        interface: null,
        reachable: true,
        role: "domain_scoped",
        owner: "system",
        ownership_confidence: "confirmed",
      },
    ],
    fallback_system_dns: ["223.5.5.5"],
    findings: [
      {
        scenario: "idle_system_utun",
        classification: "no_conflict",
        detail: null,
        blocking: false,
        summary: "idle",
        evidence: [
          {
            interface: "utun7",
            family: null,
            destination_prefix: "no-traffic-routes",
            scope: "global",
            existing_next_hop: null,
            planned_next_hop: null,
            owner: "unknown",
            ownership_confidence: "unknown",
            provider_hint: null,
            conflict_type: "idle_utun_no_traffic_routes",
            coexist_condition: null,
            user_action: "",
          },
        ],
      },
    ],
    own: {
      interface: null,
      journal_present: false,
      journal_pending: false,
      journal_stage: null,
      routes: [],
    },
    limitations: [],
    reconcile: {
      state: "idle",
      last_checked_at_ms: 1,
      last_event: null,
      checks: 0,
    },
    ...over,
  };
}

type TakeoverFixtureOverrides = {
  proxy_service?: Partial<TakeoverView["proxy_service"]>;
  active_mode?: TakeoverView["active_mode"];
  configured_mode?: TakeoverView["configured_mode"];
  transitional?: boolean;
  starting_mode?: TakeoverView["starting_mode"];
  modes?: {
    [K in keyof TakeoverView["modes"]]?: Partial<TakeoverView["modes"][K]>;
  };
  recovery?: Partial<TakeoverView["recovery"]>;
};

export function takeoverView(
  over: TakeoverFixtureOverrides = {}
): TakeoverView {
  const base: TakeoverView = {
    proxy_service: {
      running: true,
      state: "running",
      listen: "127.0.0.1:5353",
      auto_connect: false,
    },
    active_mode: "local_proxy",
    configured_mode: "local_proxy",
    transitional: false,
    starting_mode: null,
    modes: {
      local_proxy: { available: true, state: "ready", detail: null },
      system_proxy: {
        available: true,
        state: "ready",
        detail: null,
        raw_state: "disabled",
        supported: true,
      },
      transparent: {
        available: true,
        state: "ready",
        detail: null,
        requires_approval: false,
        identity_state: "match",
        installed_version: "2.0.22",
        embedded_version: "2.0.22",
      },
      tun: {
        available: true,
        state: "ready",
        detail: null,
        installable: false,
        helper_state: "ready",
        bundled_present: true,
        installed_present: true,
        simulated: false,
      },
    },
    recovery: { state: "idle", can_retry: false, detail: null },
  };
  return {
    proxy_service: {
      ...base.proxy_service,
      ...(over.proxy_service ?? {}),
    },
    active_mode: over.active_mode ?? base.active_mode,
    configured_mode: over.configured_mode ?? base.configured_mode,
    transitional: over.transitional ?? base.transitional,
    starting_mode:
      over.starting_mode !== undefined
        ? over.starting_mode
        : base.starting_mode,
    modes: {
      local_proxy: {
        ...base.modes.local_proxy,
        ...(over.modes?.local_proxy ?? {}),
      },
      system_proxy: {
        ...base.modes.system_proxy,
        ...(over.modes?.system_proxy ?? {}),
      },
      transparent: {
        ...base.modes.transparent,
        ...(over.modes?.transparent ?? {}),
      },
      tun: { ...base.modes.tun, ...(over.modes?.tun ?? {}) },
    },
    recovery: { ...base.recovery, ...(over.recovery ?? {}) },
  };
}
