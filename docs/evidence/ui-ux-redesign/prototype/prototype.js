/* MuxLayer UI/UX Redesign Prototype — interactive demo (no build step).
   All data in this file is fixture data for design review only. */

const $ = (sel, root = document) => root.querySelector(sel);

const ICONS = {
  grid: '<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>',
  cloud: '<path d="M17.5 19a4.5 4.5 0 0 0 .4-8.98A7 7 0 0 0 4.3 11.2 4 4 0 0 0 6 19h11.5z"/>',
  route: '<circle cx="6" cy="19" r="2"/><circle cx="18" cy="5" r="2"/><path d="M8 19h6a4 4 0 0 0 0-8H9a4 4 0 0 1 0-8h1"/>',
  radio: '<circle cx="12" cy="12" r="2"/><path d="M7.8 7.8a6 6 0 0 0 0 8.4M16.2 7.8a6 6 0 0 1 0 8.4M4.9 4.9a10 10 0 0 0 0 14.2M19.1 4.9a10 10 0 0 1 0 14.2"/>',
  list: '<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/>',
  message: '<path d="M21 15a4 4 0 0 1-4 4H8l-5 3V7a4 4 0 0 1 4-4h10a4 4 0 0 1 4 4z"/>',
  monitor: '<rect x="3" y="4" width="18" height="12" rx="1.5"/><path d="M8 20h8M12 16v4"/>',
  bot: '<rect x="4" y="8" width="16" height="11" rx="2"/><path d="M12 8V4M9 4h6M9 13h.01M15 13h.01M8 19v2M16 19v2"/>',
  layers: '<path d="M12 3 3 8l9 5 9-5-9-5zM3 13l9 5 9-5M3 17l9 5 9-5" opacity=".9"/>',
  pulse: '<path d="M3 12h4l2.5-7 4 14 2.5-7H21"/>',
  settings: '<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3h.1a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9v.1a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/>',
  play: '<path d="M6 4l14 8-14 8V4z"/>',
  stop: '<rect x="6" y="6" width="12" height="12" rx="1.5"/>',
  refresh: '<path d="M21 12a9 9 0 0 1-15.5 6.3L3 16M3 12a9 9 0 0 1 15.5-6.3L21 8M3 21v-5h5M21 3v5h-5"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>',
  copy: '<rect x="9" y="9" width="12" height="12" rx="2"/><path d="M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1"/>',
  check: '<path d="M20 6 9 17l-5-5"/>',
  x: '<path d="M18 6 6 18M6 6l12 12"/>',
  chevronRight: '<path d="m9 18 6-6-6-6"/>',
  chevronDown: '<path d="m6 9 6 6 6-6"/>',
  alert: '<path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0zM12 9v4M12 17h.01"/>',
  info: '<circle cx="12" cy="12" r="9"/><path d="M12 16v-4M12 8h.01"/>',
  trash: '<path d="M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6M10 11v6M14 11v6"/>',
  edit: '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L8 18l-4 1 1-4z"/>',
  more: '<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>',
  shield: '<path d="M12 3 4 6v6c0 5 3.4 8 8 9 4.6-1 8-4 8-9V6l-8-3z"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z"/>',
  download: '<path d="M12 3v12M7 10l5 5 5-5M4 21h16"/>',
  upload: '<path d="M12 21V9M7 14l5-5 5 5M4 3h16"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  terminal: '<path d="m4 17 6-5-6-5M12 19h8"/>',
  arrowUp: '<path d="m18 15-6-6-6 6"/>',
  arrowDown: '<path d="m6 9 6 6 6-6"/>',
  arrowLeft: '<path d="m15 18-6-6 6-6"/>',
  arrowRight: '<path d="m9 18 6-6-6-6"/>',
  filter: '<path d="M4 5h16l-6 7v6l-4 2v-8L4 5z"/>',
  book: '<path d="M4 5a2 2 0 0 1 2-2h14v16H6a2 2 0 0 0-2 2V5zM4 19a2 2 0 0 0 2 2h14"/>',
  plug: '<path d="M9 2v6M15 2v6M7 8h10v4a5 5 0 0 1-10 0V8zM12 17v5"/>',
  file: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8l-6-6zM14 2v6h6M8 13h8M8 17h5"/>',
  star: '<path d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1 6.2-5.5-2.9-5.5 2.9 1-6.2L3 9.6l6.2-.9L12 3z"/>',
  power: '<path d="M12 3v9M18.4 6.6a9 9 0 1 1-12.8 0"/>',
  external: '<path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/>',
  grip: '<circle cx="9" cy="6" r="1"/><circle cx="15" cy="6" r="1"/><circle cx="9" cy="12" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="9" cy="18" r="1"/><circle cx="15" cy="18" r="1"/>',
  link: '<path d="M10 13a5 5 0 0 0 7 0l2-2a5 5 0 0 0-7-7l-1 1M14 11a5 5 0 0 0-7 0l-2 2a5 5 0 0 0 7 7l1-1"/>',
  zap: '<path d="M13 2 4 14h7l-1 8 9-12h-7l1-8z"/>',
  spinner: '<path d="M21 12a9 9 0 1 1-9-9"/>',
  moon: '<path d="M21 12.8A8.5 8.5 0 1 1 11.2 3 7 7 0 0 0 21 12.8z"/>',
  sun: '<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/>',
};

function icon(name, cls = '', size = 14) {
  return `<svg class="ico ${cls}" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name] || ''}</svg>`;
}
function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

/* ── Fixtures (prototype-only) ── */
const state = {
  page: 'overview',
  theme: 'light',
  viewport: '1280',
  mode: 'normal',
  gatewayRunning: false,
  gatewayBusy: null,
  modal: null,
  toasts: [],
  tabs: { logs: 'requests', ext: 'instructions', settings: 'general' },
  selectedProvider: 'deepseek',
  providerModal: 'quick',
  providerTest: 'idle',
  providerTestResult: '',
  selectedRoute: 'r1',
  routeAddSel: '',
  routeStrategy: { r1: 'priority', r2: 'priority', r3: 'priority' },
  routeModes: { r1: 'failover', r2: 'fixed', r3: 'failover' },
  routeConditions: { r1: { ds: '无', openai: '无', anthropic: '无', kimi: '无' } },
  logTab: 'requests',
  logStatus: 'all',
  logSearch: '',
  logDrawer: null,
  logDrawerTab: 'request',
  logDrawerMode: 'converted',
  logCodeOpen: false,
  selectedSession: 's1',
  sessionFilter: 'all',
  approvalResolved: null,
  selectedClient: 'codex',
  clientApplied: { codex: true, claude_code: true, opencode: true },
  diagRan: true,
  diagBusy: false,
  open: {},
  quickStep: 1,
  quickClients: { codex: true, claude_code: true },
  instructionScope: 'claude',
  instructionsDirty: false,
  instructionsText: `# 全局开发约定\n\n- 回复使用中文，先给结论。\n- 修改代码前先读相关文件，不猜接口。\n- 不要提交未经验证的改动。\n`,
  extFilter: 'all',
  mcpQuery: '',
  skills: [
    { id: 'sk1', name: 'release-checklist', desc: '发版前的检查清单与证据收集步骤', source: 'Claude Code', enabled: true },
    { id: 'sk2', name: 'rust-audit-helper', desc: '运行 cargo audit / 依赖检查的辅助技能', source: 'Codex', enabled: false },
  ],
  settings: {
    autoLaunch: true, autoUpdate: true, checkUpdateOnStart: true,
    wakeEnabled: true, wakeSmart: false, autoCompact: true, autoCompactThreshold: 85,
    budgetEnabled: true, budgetLimit: 10, budgetAction: 'block',
    costAlertEnabled: true, costAlertLimit: 5,
    refinerBody: false, refinerThinking: false, refinerError: false, refinerProbe: true,
    proxyEnabled: false, proxyUrl: '',
    petVisible: false, petProactive: false, petClickThrough: false, petType: 'robot',
  },
  pricing: [
    { id: 'p1', provider: 'DeepSeek', model: 'deepseek-chat', input: 0.27, output: 1.1, custom: false },
    { id: 'p2', provider: 'DeepSeek', model: 'deepseek-flash', input: 0.5, output: 2.0, custom: false },
    { id: 'p3', provider: 'OpenAI Work', model: 'gpt-5.2', input: 1.75, output: 14.0, custom: false },
    { id: 'p4', provider: 'Anthropic Claude', model: 'claude-opus-4-5', input: 5.0, output: 25.0, custom: true },
  ],
  mcpServers: [
    { id: 'm1', name: 'filesystem', cmd: 'npx -y @modelcontextprotocol/server-filesystem /workspace', clients: ['Codex', 'Claude Code'], env: ['WORKSPACE_ROOT'], status: 'valid', note: '' },
    { id: 'm2', name: 'github', cmd: 'npx -y @modelcontextprotocol/server-github', clients: ['Claude Code'], env: ['GITHUB_TOKEN'], status: 'warning', note: 'GITHUB_TOKEN 未设置' },
    { id: 'm3', name: 'playwright', cmd: 'npx -y @playwright/mcp@latest', clients: ['Codex', 'OpenCode'], env: [], status: 'valid', note: '' },
  ],
  providers: [
    { id: 'deepseek', name: 'DeepSeek', mark: 'DS', url: 'https://api.deepseek.com', type: 'deepseek', model: 'deepseek-chat', active: true, key: 'sk-ds-••••••••3f91', protocols: ['Chat', 'Responses', 'Anthropic'], health: 'ok', healthText: '可用', success: '98.7%', latency: '1.8s', p95: '4.2s', req24: '142', cost7: '$2.84', lastError: null, timeout: 120 },
    { id: 'openai', name: 'OpenAI Work', mark: 'OA', url: 'https://api.openai.com/v1', type: 'openai', model: 'gpt-5.2', active: false, key: 'sk-oa-••••••••b2c4', protocols: ['Chat'], health: 'ok', healthText: '可用', success: '99.4%', latency: '2.4s', p95: '6.1s', req24: '86', cost7: '$4.36', lastError: null, timeout: 120 },
    { id: 'anthropic', name: 'Anthropic Claude', mark: 'AN', url: 'https://api.anthropic.com', type: 'anthropic', model: 'claude-opus-4-5', active: false, key: 'sk-ant-••••••••a91e', protocols: ['Chat', 'Responses'], health: 'warn', healthText: '探测失败', success: '96.1%', latency: '3.1s', p95: '9.4s', req24: '31', cost7: '$1.92', lastError: '最近探测 401 · api key invalid', timeout: 120 },
    { id: 'kimi', name: 'Kimi Coding', mark: 'KM', url: 'https://api.moonshot.cn', type: 'kimi', model: 'kimi-k2-thinking', active: false, key: 'sk-km-••••••••77d0', protocols: ['Chat'], health: 'ok', healthText: '可用', success: '96.8%', latency: '2.1s', p95: '5.8s', req24: '19', cost7: '$0.64', lastError: null, timeout: 120 },
  ],
  routes: [
    { id: 'r1', name: 'Codex Default', protocol: 'openai_responses', protocolLabel: 'OpenAI Responses', client: 'Codex CLI', isDefault: true, members: [
      { id: 'deepseek', name: 'DeepSeek', model: 'deepseek-chat', active: true, tag: '原生代理', cond: '无' },
      { id: 'openai', name: 'OpenAI Work', model: 'gpt-5.2', active: false, tag: '协议转换', cond: '无' },
      { id: 'anthropic', name: 'Anthropic Claude', model: 'claude-opus-4-5', active: false, tag: '协议转换', cond: '无' },
      { id: 'kimi', name: 'Kimi Coding', model: 'kimi-k2-thinking', active: false, tag: '协议转换', cond: '无' },
    ], stats: { req: 218, success: '97.2%', latency: '1.9s', cost: '$4.82' } },
    { id: 'r2', name: 'Claude Code Default', protocol: 'anthropic_messages', protocolLabel: 'Anthropic Messages', client: 'Claude Code', isDefault: true, members: [
      { id: 'deepseek', name: 'DeepSeek', model: 'deepseek-chat', active: true, tag: '协议转换', cond: '无' },
      { id: 'anthropic', name: 'Anthropic Claude', model: 'claude-opus-4-5', active: false, tag: '原生代理', cond: '无' },
    ], stats: { req: 96, success: '98.9%', latency: '2.1s', cost: '$2.14' } },
    { id: 'r3', name: 'Chat Completions Default', protocol: 'openai_chat_completions', protocolLabel: 'OpenAI Chat Completions', client: 'Cursor / SDK', isDefault: true, members: [
      { id: 'openai', name: 'OpenAI Work', model: 'gpt-5.2', active: true, tag: '原生代理', cond: '无' },
      { id: 'deepseek', name: 'DeepSeek', model: 'deepseek-chat', active: false, tag: '协议转换', cond: '无' },
    ], stats: { req: 74, success: '95.9%', latency: '2.3s', cost: '$1.28' } },
  ],
  logs: [
    { id: 'req_0281', time: '12-15 12:26:00', status: 200, model: 'deepseek-chat', provider: 'DeepSeek', route: '/v1/responses', profile: 'Codex Default', client: 'Codex CLI', latency: '2.7s', din: '1,420', dout: '120', cost: '$0.00051', source: 'gateway', input: '{"model":"deepseek-chat","stream":true,"input":"检查网关发布脚本"}', converted: '{"model":"deepseek-chat","messages":[{"role":"user","content":"检查网关发布脚本"}]}', output: '{"choices":[{"message":{"content":"已检查发布脚本，发现 1 个问题。"}}]}', error: null },
    { id: 'req_0280', time: '12-15 11:50:00', status: 503, model: 'claude-opus-4-5', provider: 'Anthropic Claude', route: '/v1/messages', profile: 'Claude Code Default', client: 'Claude Code', latency: '1.1s', din: '4,800', dout: '0', cost: '$0', source: 'gateway', input: '{"model":"claude-opus-4-5","messages":[{"role":"user","content":"重构鉴权中间件"}]}', converted: '{"model":"claude-opus-4-5","messages":[{"role":"user","content":"重构鉴权中间件"}]}', output: '', error: { code: 'UPSTREAM_503', message: 'upstream returned 503 Service Unavailable', hint: '备用供应商未启用或不可用；检查路由顺序与供应商健康状态。', provider: 'Anthropic Claude', fallback: '未切换：故障转移已触发，但下一个候选 OpenAI Work 返回 401' } },
    { id: 'req_0279', time: '12-15 09:38:00', status: 200, model: 'gpt-5.2', provider: 'OpenAI Work', route: '/v1/responses', profile: 'Codex Default', client: 'Codex CLI', latency: '1.5s', din: '2,310', dout: '186', cost: '$0.00664', source: 'gateway', input: '{"model":"gpt-5.2","input":"总结失败日志"}', converted: '{"model":"gpt-5.2","messages":[{"role":"user","content":"总结失败日志"}]}', output: '{"choices":[{"message":{"content":"失败集中在 503 与 429。"}}]}', error: null },
    { id: 'req_0278', time: '12-15 08:50:00', status: 502, model: 'deepseek-flash', provider: 'DeepSeek', route: '/v1/chat/completions', profile: 'Chat Completions Default', client: 'OpenAI SDK', latency: '240ms', din: '980', dout: '0', cost: '$0', source: 'gateway', input: '{"model":"deepseek-flash","messages":[{"role":"user","content":"ping"}]}', converted: '', output: '', error: { code: 'UPSTREAM_CONNECTION_RESET', message: 'upstream connection reset before response headers', hint: '上游连接在响应前被重置，通常为网络抖动或供应商侧限流。', provider: 'DeepSeek', fallback: '已重试 1 次，仍失败' } },
    { id: 'req_0277', time: '12-15 08:14:00', status: 200, model: 'deepseek-chat', provider: 'DeepSeek', route: '/v1/messages', profile: 'Claude Code Default', client: 'Claude Code', latency: '1.9s', din: '3,120', dout: '240', cost: '$0.00111', source: 'claude_session', input: '{"role":"user","content":"运行测试套件"}', converted: '{"model":"deepseek-chat","messages":[{"role":"user","content":"运行测试套件"}]}', output: '{"role":"assistant","content":"pnpm test:run 已通过 522 项测试。"}', error: null },
    { id: 'req_0276', time: '12-15 07:37:00', status: 429, model: 'deepseek-flash', provider: 'DeepSeek', route: '/v1/messages', profile: 'Claude Code Default', client: 'Claude Code', latency: '310ms', din: '1,180', dout: '0', cost: '$0', source: 'claude_session', input: '{"role":"user","content":"解释这个错误"}', converted: '', output: '', error: { code: 'RATE_LIMITED', message: 'rate limit exceeded; retry after 20s', hint: '供应商限流。可等待冷却后重试，或在路由中启用故障转移。', provider: 'DeepSeek', fallback: '冷却 20s 后恢复' } },
    { id: 'req_0275', time: '12-15 06:58:00', status: 200, model: 'kimi-k2-thinking', provider: 'Kimi Coding', route: '/v1/chat/completions', profile: 'Chat Completions Default', client: 'Cursor', latency: '2.4s', din: '2,040', dout: '412', cost: '$0.00225', source: 'gateway', input: '{"model":"kimi-k2-thinking","messages":[{"role":"user","content":"优化类型定义"}]}', converted: '{"model":"kimi-k2-thinking","messages":[{"role":"user","content":"优化类型定义"}]}', output: '{"choices":[{"message":{"content":"建议将联合类型收敛为判别联合。"}}]}', error: null },
    { id: 'req_0274', time: '12-14 23:12:00', status: 200, model: 'deepseek-chat', provider: 'DeepSeek', route: '/v1/responses', profile: 'Codex Default', client: 'Codex CLI', latency: '1.4s', din: '9,240', dout: '640', cost: '$0.00320', source: 'codex_session', input: '{"input":"排查工具冲突"}', converted: '{"model":"deepseek-chat","messages":[{"role":"user","content":"排查工具冲突"}]}', output: '{"choices":[{"message":{"content":"web_search 与其他工具不能并用，已降级记录。"}}]}', error: null },
  ],
  sessions: [
    { id: 's1', title: '修复网关发布检查', agent: 'CodeLeveler', project: '/workspace/AgentGate', updated: '2 分钟前', status: 'running', runtime: 'online', summary: '正在运行 release preflight 并等待审批', messages: [
      { who: 'user', text: '运行发布前检查，确认 2.0.13 候选包没有阻塞项。' },
      { who: 'assistant', text: '我会先检查工作区状态，然后运行 release preflight 脚本。', tool: 'shell · git status --short' },
      { who: 'assistant', text: '发现需要删除一个临时测试文件，等待你的审批。', streaming: true },
    ] },
    { id: 's2', title: '重构鉴权中间件', agent: 'Claude Code', project: '/workspace/api-gateway', updated: '1 小时前', status: 'idle', runtime: 'history', summary: '已完成 6 轮对话，等待继续', messages: [
      { who: 'user', text: '把鉴权中间件拆成 token 校验与权限检查两层。' },
      { who: 'assistant', text: '已完成拆分，并补充了 4 个单元测试。' },
    ] },
    { id: 's3', title: '排查 DeepSeek 工具冲突', agent: 'Codex', project: '/workspace/AgentGate', updated: '昨天 23:12', status: 'done', runtime: 'history', summary: '定位并修复 web_search 混合工具 400', messages: [
      { who: 'user', text: '为什么 Codex 使用 DeepSeek 时带 web_search 会 400？' },
      { who: 'assistant', text: '转换路径下 web_search 不能与其他函数工具共存，已改为显式降级并记录诊断。' },
    ] },
  ],
  clients: [
    { id: 'codex', name: 'Codex', mark: 'CX', desc: 'OpenAI 命令行编程助手', status: 'applied', path: '~/.codex/config.toml', auth: 'auth.json · key_swap', detected: true },
    { id: 'claude_code', name: 'Claude Code', mark: 'CC', desc: 'Anthropic 终端编程助手', status: 'applied', path: '~/.claude/settings.json', auth: 'inline_token', detected: true },
    { id: 'opencode', name: 'OpenCode', mark: 'OC', desc: '开源终端编程助手', status: 'detected', path: '~/.config/opencode/opencode.json', auth: 'provider config', detected: true },
    { id: 'gemini', name: 'Gemini CLI', mark: 'GM', desc: 'Google 命令行助手', status: 'none', path: '~/.gemini/settings.json', auth: 'env / settings', detected: false },
    { id: 'atomcode', name: 'AtomCode', mark: 'AT', desc: 'AtomCode CLI', status: 'none', path: '~/.atomcode/config.json', auth: 'token', detected: false },
    { id: 'claude_desktop', name: 'Claude Desktop', mark: 'CD', desc: '桌面应用 profile', status: 'none', path: '~/Library/Application Support/Claude/...', auth: 'profile', detected: false },
    { id: 'kimi', name: 'Kimi CLI', mark: 'KM', desc: 'Kimi 命令行助手', status: 'none', path: '~/.kimi/config.toml', auth: 'token', detected: false },
    { id: 'grok', name: 'Grok Build', mark: 'GR', desc: 'Grok CLI', status: 'none', path: '~/.grok/config.json', auth: 'token', detected: false },
    { id: 'dsh', name: 'DeepSeek Harness', mark: 'DH', desc: 'DeepSeek 实验性 CLI', status: 'none', path: '~/.dsh/config.json', auth: 'token', detected: false },
    { id: 'codeleveler', name: 'CodeLeveler', mark: 'CL', desc: 'CodeLeveler 本地 Agent', status: 'none', path: '~/.leveler/config.json', auth: 'token', detected: false },
  ],
  mcps: [],
};

state.mcps = state.mcpServers;

const PAGE_META = {
  overview: { title: '概览' },
  providers: { title: '供应商' },
  routes: { title: '路由' },
  gateway: { title: '网关' },
  logs: { title: '日志与用量' },
  sessions: { title: '会话' },
  clients: { title: '客户端' },
  'agent-gateway': { title: 'Agent Gateway' },
  extensions: { title: '指令与扩展' },
  diagnostics: { title: '诊断' },
  settings: { title: '设置' },
  'quick-setup': { title: '快速配置' },
};

const NAV = [
  { section: '', items: [
    { id: 'overview', label: '概览', icon: 'grid' },
    { id: 'providers', label: '供应商', icon: 'cloud' },
    { id: 'routes', label: '路由', icon: 'route' },
    { id: 'gateway', label: '网关', icon: 'radio' },
    { id: 'logs', label: '日志与用量', icon: 'list' },
    { id: 'sessions', label: '会话', icon: 'message' },
  ] },
  { section: '接入', items: [
    { id: 'clients', label: '客户端', icon: 'monitor' },
    { id: 'agent-gateway', label: 'Agent Gateway', icon: 'bot' },
    { id: 'extensions', label: '指令与扩展', icon: 'layers' },
  ] },
  { section: '系统', items: [
    { id: 'diagnostics', label: '诊断', icon: 'pulse' },
    { id: 'settings', label: '设置', icon: 'settings' },
  ] },
];

const gatewayRunning = () => state.gatewayRunning || state.mode === 'running';

function toast(msg, type = 'ok') {
  const id = Math.random().toString(36).slice(2);
  state.toasts.push({ id, msg, type });
  paintToasts();
  setTimeout(() => { state.toasts = state.toasts.filter((t) => t.id !== id); paintToasts(); }, 3200);
}
function paintToasts() {
  $('#toasts').innerHTML = state.toasts.map((t) =>
    `<div class="toast ${t.type}">${icon(t.type === 'error' ? 'alert' : t.type === 'warn' ? 'info' : 'check')}<span>${esc(t.msg)}</span></div>`
  ).join('');
}

/* ── Shared UI fragments ── */
function pageHead(title, desc, actions = '') {
  return `<div class="page-head"><div><h1>${esc(title)}</h1>${desc ? `<p>${esc(desc)}</p>` : ''}</div>${actions ? `<div class="actions">${actions}</div>` : ''}</div>`;
}
function stateBlock(ic, title, desc, actions = '') {
  return `<div class="panel"><div class="state">${icon(ic, '', 26)}<div class="title">${esc(title)}</div><div class="desc">${esc(desc)}</div>${actions ? `<div class="actions">${actions}</div>` : ''}</div></div>`;
}
function skeletonPage() {
  const lines = Array.from({ length: 8 }, (_, i) => `<div class="skeleton sk-line" style="width:${[92, 78, 85, 63, 88, 72, 80, 58][i]}%"></div>`).join('');
  return `<div class="panel"><div class="panel-body">${lines}</div></div><div class="panel"><div class="panel-body">${Array.from({ length: 4 }, (_, i) => `<div class="skeleton sk-line" style="width:${[95, 66, 82, 48][i]}%"></div>`).join('')}</div></div>`;
}
function errorPanel(message, detail = '本机服务未返回数据。检查应用权限或运行诊断后重试。') {
  return stateBlock('alert', message, detail,
    `<button class="btn btn-primary" data-action="reset-mode">${icon('refresh')}重试</button><button class="btn" data-action="diag-run">${icon('pulse')}运行诊断</button>`);
}
function statusDot(kind) { return `<span class="dot ${kind}"></span>`; }
function panel(title, body, right = '', cls = '') {
  return `<section class="panel ${cls}">${title ? `<div class="panel-head"><h2>${esc(title)}</h2>${right ? `<div class="right">${right}</div>` : ''}</div>` : ''}${body}</section>`;
}
function skillTag(text, cls = '') { return `<span class="tag ${cls}">${esc(text)}</span>`; }

function providerRow(p) {
  const healthCls = p.health === 'ok' ? 'ok' : p.health === 'warn' ? 'warn' : 'err';
  return `<tr class="clickable" data-action="provider-open" data-id="${p.id}">
    <td><div class="provider-cell"><div class="provider-avatar">${esc(p.mark)}</div><div><div class="name">${esc(p.name)} ${p.active ? skillTag('当前', 'accent') : ''}</div><div class="sub">${esc(p.url)}</div></div></div></td>
    <td><div class="mono">${esc(p.model)}</div><div class="sub">${p.timeout}s 超时</div></td>
    <td><div class="row wrap">${p.protocols.map((x) => skillTag(x, 'outline')).join('')}</div></td>
    <td class="mono">${esc(p.key)}</td>
    <td><div class="status ${healthCls}">${statusDot(healthCls === 'ok' ? 'ok' : healthCls === 'warn' ? 'warn' : 'err')}${esc(p.healthText)}</div><div class="sub">${esc(p.success)} · ${esc(p.latency)} · 24h ${esc(p.req24)} 次</div></td>
    <td><div class="row" style="justify-content:flex-end">
      <button class="btn btn-sm" data-action="provider-test" data-id="${p.id}">测试</button>
      <button class="btn btn-sm btn-ghost btn-icon" title="编辑" aria-label="编辑" data-action="provider-edit" data-id="${p.id}">${icon('edit')}</button>
    </div></td>
  </tr>`;
}

/* ── Pages ── */
function pageOverview() {
  const running = gatewayRunning();
  if (state.mode === 'loading') return pageHead('概览', '网关状态、当前路由与最近请求。') + skeletonPage();
  if (state.mode === 'error') return pageHead('概览', '网关状态、当前路由与最近请求。') + errorPanel('无法读取本机网关状态', '状态接口超时。界面不会把旧状态当作实时在线，请重试。');
  if (state.mode === 'empty') {
    return pageHead('概览', '还没有完成配置。按下面三步接入第一个模型请求。') + `
      <div class="panel"><div class="panel-body">
        <div class="section-title" style="font-size:13px">第一次使用 MuxLayer</div>
        <p class="hint" style="max-width:640px;margin:0 0 14px">粘贴一个供应商 API Key，选择要接入的本地客户端，然后启动网关发送第一条请求。全程不会改动你的密钥文件之外的系统配置。</p>
        <div class="mode-switch" style="grid-template-columns:repeat(3,1fr)">
          <div class="mode-card on"><span class="n" style="width:20px;height:20px;border-radius:50%;background:var(--accent);color:var(--on-accent);display:grid;place-items:center;font-size:11px;font-weight:600">1</span><div><div class="t">连接供应商</div><div class="d">粘贴 API Key 自动识别，或手动填写</div></div></div>
          <div class="mode-card"><span class="n" style="width:20px;height:20px;border-radius:50%;background:var(--surface-3);display:grid;place-items:center;font-size:11px;font-weight:600">2</span><div><div class="t">选择客户端</div><div class="d">Codex / Claude Code 等 10 个客户端</div></div></div>
          <div class="mode-card"><span class="n" style="width:20px;height:20px;border-radius:50%;background:var(--surface-3);display:grid;place-items:center;font-size:11px;font-weight:600">3</span><div><div class="t">启动并验证</div><div class="d">启动网关，发送真实请求确认链路</div></div></div>
        </div>
        <div class="row" style="margin-top:14px">
          <button class="btn btn-primary" data-action="goto" data-page="quick-setup">${icon('zap')}开始配置</button>
          <button class="btn" data-action="goto" data-page="providers">手动添加供应商</button>
          <span class="hint">也可以之后在「设置 → 通用」重新打开快速配置</span>
        </div>
      </div></div>`;
  }
  const overviewGate = running
    ? `<div class="callout accent"><span class="dot ok pulse" style="margin-top:5px"></span><div style="flex:1"><div class="title">网关运行中 · 127.0.0.1:9090</div><div class="body">活跃供应商 DeepSeek · 路由 Codex Default 正在使用故障转移 · 已运行 02:14:07</div></div><button class="btn" data-action="gateway-stop">${icon('stop')}停止</button></div>`
    : `<div class="callout warn">${icon('alert')}<div style="flex:1"><div class="title">网关未启动</div><div class="body">供应商和路由已就绪，启动本机网关后客户端请求才会被转发。</div></div><button class="btn btn-primary" data-action="gateway-start">${icon('play')}启动网关</button></div>`;
  const rows = state.logs.slice(0, 5).map((l) => {
    const ok = l.status < 400;
    return `<tr class="clickable" data-action="log-open" data-id="${l.id}">
      <td class="mono">${esc(l.time.slice(6))}</td>
      <td><span class="log-status ${ok ? 'ok' : 'err'}">${l.status}</span></td>
      <td><div>${esc(l.model)}</div><div class="sub">${esc(l.provider)}</div></td>
      <td><div>${esc(l.route)}</div><div class="sub">${esc(l.client)}</div></td>
      <td class="num mono">${esc(l.latency)}</td>
      <td class="num mono">${esc(l.cost)}</td>
    </tr>`;
  }).join('');
  const bars = [42, 31, 58, 26, 74, 68, 92, 80, 46, 62, 54, 88, 76, 94].map((v, i) => {
    const err = i % 4 === 3 ? Math.round(v * .1) : 0;
    return `<div class="bar-col"><div class="bar" style="height:${v}%"><div class="err" style="height:${err}%"></div></div><span class="day">${['一', '二', '三', '四', '五', '六', '日', '一', '二', '三', '四', '五', '六', '日'][i]}</span></div>`;
  }).join('');
  return pageHead('概览', '当前网关与路由状态；完整分析与历史在「日志与用量」。') + `
    ${overviewGate}
    <div style="height:12px"></div>
    <div class="stat-strip">
      <div class="stat"><div class="label">今日请求</div><div class="value">128</div><div class="sub">成功 126 · 失败 2</div></div>
      <div class="stat"><div class="label">错误率</div><div class="value">1.6%</div><div class="sub">近 24 小时</div></div>
      <div class="stat"><div class="label">P95 延迟</div><div class="value">2.1s</div><div class="sub">平均 1.4s</div></div>
      <div class="stat"><div class="label">今日费用</div><div class="value">$1.84</div><div class="sub">预算 $10.00</div></div>
      <div class="stat"><div class="label">活跃供应商</div><div class="value sm">DeepSeek</div><div class="sub">默认模型 deepseek-chat</div></div>
      <div class="stat"><div class="label">活跃路由</div><div class="value sm">Codex Default</div><div class="sub">故障转移 · 4 个候选</div></div>
    </div>
    <div style="height:12px"></div>
    <div style="display:grid;grid-template-columns:minmax(0,1.6fr) minmax(0,1fr);gap:12px">
      ${panel('最近请求', `<div class="table-wrap"><table class="table"><thead><tr><th>时间</th><th>状态</th><th>模型 / 供应商</th><th>路由 / 客户端</th><th class="num">延迟</th><th class="num">成本</th></tr></thead><tbody>${rows}</tbody></table></div>`, `<button class="btn btn-sm btn-ghost" data-action="goto" data-page="logs">查看全部 ${icon('arrowRight')}</button>`)}
      <div>
        ${panel('当前配置', `<div class="panel-body">
          <div class="kv">
            <dt>供应商</dt><dd><span class="strong">DeepSeek</span> <span class="tag accent">当前</span></dd>
            <dt>路由</dt><dd>Codex Default <span class="tag">故障转移</span></dd>
            <dt>客户端</dt><dd>3 / 10 已接入 <button class="btn btn-sm btn-ghost" data-action="goto" data-page="clients">管理</button></dd>
            <dt>快速配置</dt><dd><button class="btn btn-sm btn-ghost" data-action="goto" data-page="quick-setup">重新运行向导</button></dd>
          </div>
        </div>`)}
        ${panel('近 7 天请求', `<div class="panel-body"><div class="row" style="justify-content:space-between;margin-bottom:2px"><span class="hint">按日统计，成功 / 错误</span><span class="legend"><span><i style="background:var(--accent)"></i>成功</span><span><i style="background:var(--danger)"></i>错误</span></span></div><div class="bars">${bars}</div></div>`, `<button class="btn btn-sm btn-ghost" data-action="goto" data-page="logs" data-tab="usage">用量分析 ${icon('arrowRight')}</button>`)}
      </div>
    </div>`;
}

function pageProviders() {
  if (state.mode === 'loading') return pageHead('供应商', '模型供应商、密钥与连通性。') + skeletonPage();
  if (state.mode === 'error') return pageHead('供应商', '模型供应商、密钥与连通性。') + errorPanel('无法读取供应商列表', '供应商数据库不可用。已有配置未被修改。');
  const actions = `<button class="btn" data-action="toast" data-msg="本地模型扫描属于低频率操作（原型演示）">${icon('monitor')}本地模型</button><button class="btn" data-action="toast" data-msg="节点测速会发送 1-token 探测并计费（原型演示）">${icon('zap')}测速</button><button class="btn btn-primary" data-action="open-provider-add">${icon('plus')}添加供应商</button>`;
  if (state.mode === 'empty') return pageHead('供应商', '模型供应商、密钥与连通性。', `<button class="btn btn-primary" data-action="open-provider-add">${icon('plus')}添加供应商</button>`) + stateBlock('cloud', '还没有供应商', '添加第一个模型供应商后，路由和网关才能转发请求。', `<button class="btn btn-primary" data-action="open-provider-add">${icon('plus')}添加供应商</button><button class="btn" data-action="goto" data-page="quick-setup">使用快速配置</button>`);
  const q = (state.providerSearch || '').toLowerCase();
  const list = state.providers.filter((p) => !q || p.name.toLowerCase().includes(q) || p.model.toLowerCase().includes(q) || p.url.toLowerCase().includes(q));
  return pageHead('供应商', '模型供应商、密钥与连通性。健康状态只在异常时展开详情。', actions) + `
    <div class="panel">
      <div class="panel-head">
        <div class="row" style="gap:10px;flex:1">
          <div class="search-box" style="width:260px">${icon('search')}<input class="input" id="provider-search" data-input="provider-search" placeholder="搜索名称、模型或地址" value="${esc(state.providerSearch || '')}" /></div>
          <span class="meta">${list.length} 个供应商 · 1 个当前</span>
        </div>
        <div class="right"><span class="legend"><span><i style="background:var(--success)"></i>可用</span><span><i style="background:var(--warning)"></i>探测异常</span></span></div>
      </div>
      ${list.length ? `<div class="table-wrap"><table class="table">
        <thead><tr><th>供应商</th><th>默认模型</th><th>协议</th><th>API 密钥</th><th>健康状态（24h）</th><th></th></tr></thead>
        <tbody>${list.map(providerRow).join('')}</tbody>
      </table></div>` : `<div class="state">${icon('search', '', 26)}<div class="title">没有匹配的供应商</div><div class="desc">清除搜索词查看全部 ${state.providers.length} 个供应商。</div><div class="actions"><button class="btn" data-action="clear-provider-search">清除搜索</button></div></div>`}
    </div>
    <p class="hint" style="margin:10px 2px 0">当前供应商是「新建路由」和未单独配置路由时的默认值；每个路由也可以在路由页选择自己的主供应商。点击任意行查看详情、测试或编辑。</p>`;
}

function pageRoutes() {
  if (state.mode === 'loading') return pageHead('路由', '按客户端与协议把请求分流到供应商，并配置故障转移。') + skeletonPage();
  if (state.mode === 'error') return pageHead('路由', '按客户端与协议把请求分流到供应商，并配置故障转移。') + errorPanel('无法读取路由配置', '路由配置接口失败；当前显示不是空配置。');
  const headActions = `<button class="btn" data-action="open-route-template">${icon('layers')}场景模板</button><button class="btn btn-primary" data-action="open-route-create">${icon('plus')}创建配置</button>`;
  if (state.mode === 'empty' || state.routes.length === 0) return pageHead('路由', '按客户端与协议把请求分流到供应商，并配置故障转移。', `<button class="btn btn-primary" data-action="open-route-create">${icon('plus')}创建配置</button>`) + stateBlock('route', '还没有路由配置', '创建一个路由配置，为某个客户端入口指定供应商与故障转移顺序。', `<button class="btn btn-primary" data-action="open-route-create">${icon('plus')}创建配置</button>`);
  const route = state.routes.find((r) => r.id === state.selectedRoute) || state.routes[0];
  const mode = state.routeModes[route.id] || 'failover';
  const left = `<section class="panel" style="align-self:start">${state.routes.map((r) => {
    const m = state.routeModes[r.id] || 'failover';
    return `<button class="list-row ${r.id === route.id ? 'selected' : ''}" style="width:100%;border:0;background:${r.id === route.id ? 'var(--accent-soft)' : 'transparent'};text-align:left" data-action="route-select" data-id="${r.id}" ${r.id === route.id ? 'aria-current="true"' : ''}>
      <div class="main"><div class="title">${esc(r.name)}</div><div class="sub">${esc(r.protocolLabel)} · ${esc(r.client)}</div><div class="sub" style="margin-top:2px">当前：${esc(r.members.find((m) => m.active)?.name || '--')}</div></div>
      <span class="tag ${m === 'failover' ? 'accent' : ''}">${m === 'failover' ? '故障转移' : '固定'}</span>
    </button>`;
  }).join('')}</section>`;
  const priorityRows = route.members.map((m, i) => {
    const cond = state.routeConditions[route.id]?.[m.id] || m.cond || '无';
    return `<div class="priority-item">
      <span class="grip">${icon('grip')}</span><span class="idx">${i + 1}</span>
      <div style="flex:1;min-width:0"><div class="row" style="gap:6px"><span class="name">${esc(m.name)}</span>${m.active ? skillTag('主供应商', 'accent') : ''}<span class="tag outline">${esc(m.tag)}</span>${cond !== '无' ? skillTag('条件：' + cond, 'info') : ''}</div><div class="meta">${esc(m.model)}${m.id === 'deepseek' ? ' · deepseek' : m.id === 'openai' ? ' · openai' : m.id === 'anthropic' ? ' · anthropic' : ' · kimi'}</div></div>
      <div class="row" style="gap:2px">
        <button class="ico-btn" title="设置条件" aria-label="设置条件" data-action="open-route-condition" data-id="${m.id}">${icon('filter')}</button>
        ${!m.active ? `<button class="ico-btn" title="设为主供应商" aria-label="设为主供应商" data-action="route-set-primary" data-id="${m.id}">${icon('star')}</button>` : ''}
        <button class="ico-btn" title="上移" aria-label="上移" data-action="route-move" data-id="${m.id}" data-dir="-1" ${i === 0 ? 'disabled style="opacity:.35"' : ''}>${icon('arrowUp')}</button>
        <button class="ico-btn" title="下移" aria-label="下移" data-action="route-move" data-id="${m.id}" data-dir="1" ${i === route.members.length - 1 ? 'disabled style="opacity:.35"' : ''}>${icon('arrowDown')}</button>
        <button class="ico-btn danger" title="从路由移除" aria-label="从路由移除" data-action="route-remove" data-id="${m.id}">${icon('trash')}</button>
      </div>
    </div>`;
  }).join('');
  const unused = state.providers.filter((p) => !route.members.some((m) => m.id === p.id));
  const strategyLabels = { priority: '列表顺序', cheapest: '优先最便宜', fastest: '优先最快' };
  return pageHead('路由', '按客户端与协议把请求分流到供应商，并配置故障转移。', headActions) + `
    <div class="split wide-left">
      ${left}
      <section class="panel">
        <div class="panel-head">
          <div><div class="row" style="gap:8px"><h2 style="font-size:15px">${esc(route.name)}</h2><button class="btn btn-sm btn-ghost btn-icon" title="重命名" aria-label="重命名" data-action="toast" data-msg="重命名入口紧邻配置名称（原型演示）">${icon('edit')}</button>${route.isDefault ? skillTag('此协议的默认配置', '') : ''}</div><div class="hint" style="margin-top:2px">${esc(route.protocolLabel)} · 客户端入口 ${esc(route.client)}</div></div>
          <div class="right">${!route.isDefault ? `<button class="btn btn-sm" data-action="route-set-default">设为默认</button>` : ''}<button class="btn btn-sm btn-ghost btn-icon" title="删除路由" aria-label="删除路由" data-action="route-delete-open">${icon('trash')}</button></div>
        </div>
        <div class="panel-body">
          <div class="section">
            <div class="section-title">处理模式</div>
            <div class="mode-switch">
              <button class="mode-card ${mode === 'fixed' ? 'on' : ''}" data-action="route-mode" data-mode="fixed">
                ${icon('star')}<div><div class="t">固定</div><div class="d">始终使用主供应商；失败直接返回错误，不切换。</div></div>
              </button>
              <button class="mode-card ${mode === 'failover' ? 'on' : ''}" data-action="route-mode" data-mode="failover">
                ${icon('route')}<div><div class="t">故障转移</div><div class="d">主供应商失败时按顺序尝试下一个候选，冷却后自动恢复。</div></div>
              </button>
            </div>
            ${mode === 'failover' ? `<div class="row" style="margin-top:10px;gap:10px"><span class="field-label">候选排序</span>
              <select class="select" style="width:180px" data-select="route-strategy" aria-label="候选排序">
                ${Object.entries(strategyLabels).map(([k, v]) => `<option value="${k}" ${state.routeStrategy[route.id] === k ? 'selected' : ''}>${v}</option>`).join('')}
              </select>
              <span class="hint">触发条件：HTTP 402 / 429 / 5xx、超时、余额不足与限流关键词。</span></div>`
            : `<p class="hint" style="margin:8px 0 0">固定模式下不读取下面的备用顺序；只有主供应商会被调用。</p>`}
          </div>
          <div class="section">
            <div class="row" style="justify-content:space-between"><div class="section-title" style="margin:0">供应商顺序</div>${mode === 'failover' ? `<span class="hint">失败时按此顺序切换 · ${route.members.filter((m) => { const pr = state.providers.find((p) => p.id === m.id); return !pr || pr.health !== 'warn'; }).length}/${route.members.length} 可用</span>` : `<span class="hint">主供应商：${esc(route.members.find((m) => m.active)?.name || '未设置')}</span>`}</div>
            <p class="hint" style="margin:4px 0 8px">${mode === 'failover' ? '第一位是主供应商，其余为备用。冷却中的供应商会被跳过。' : '固定模式下，点击行右侧星标可切换主供应商；顺序不影响调用。'}</p>
            ${priorityRows}
            ${unused.length ? `<div class="row" style="margin-top:10px;gap:8px">
              <select class="select" style="width:220px" data-select="route-add" aria-label="选择要添加的供应商">
                <option value="">选择供应商…</option>
                ${unused.map((p) => `<option value="${p.id}">${esc(p.name)}${p.health === 'warn' ? '（探测异常）' : ''}</option>`).join('')}
              </select>
              <button class="btn btn-sm" data-action="route-add-provider" ${state.routeAddSel ? '' : 'disabled'}>${icon('plus')}添加</button>
              ${state.routeAddSel ? '' : '<span class="hint">先选择一个供应商</span>'}
            </div>` : `<p class="hint" style="margin:10px 0 0">所有供应商都已在此路由中。</p>`}
          </div>
          <div class="section">
            <div class="row" style="justify-content:space-between">
              <div class="section-title" style="margin:0">运行数据 · 近 7 天</div>
              <button class="btn btn-sm btn-ghost" data-action="goto" data-page="logs" data-tab="usage">用量明细 ${icon('arrowRight')}</button>
            </div>
            <div class="row wrap" style="gap:18px;margin-top:8px">
              <div><div class="hint">请求</div><div class="strong">${route.stats.req}</div></div>
              <div><div class="hint">成功率</div><div class="strong">${route.stats.success}</div></div>
              <div><div class="hint">平均延迟</div><div class="strong">${route.stats.latency}</div></div>
              <div><div class="hint">费用</div><div class="strong">${route.stats.cost}</div></div>
            </div>
          </div>
        </div>
      </section>
    </div>`;
}

function pageGateway() {
  const running = gatewayRunning();
  if (state.mode === 'loading') return pageHead('网关', '本机 OpenAI / Anthropic 兼容代理。所有网关运行与行为配置只在这里维护。') + skeletonPage();
  if (state.mode === 'error') return pageHead('网关', '本机 OpenAI / Anthropic 兼容代理。所有网关运行与行为配置只在这里维护。') + `
    <div class="callout err">${icon('alert')}<div style="flex:1"><div class="title">网关启动失败：端口 9090 已被占用</div><div class="body">无法绑定 127.0.0.1:9090。请停止占用该端口的进程，或修改下方监听端口后重新启动。</div><div class="actions"><button class="btn btn-primary" data-action="reset-mode">重试</button><button class="btn" data-action="focus-port">修改端口</button></div></div></div>
    <div style="height:12px"></div>${panel('运行配置', `<div class="panel-body"><div class="form-grid">
      <div class="field"><label for="gw-host">监听地址</label><input class="input" id="gw-host" value="127.0.0.1" /></div>
      <div class="field"><label for="gw-port">端口</label><input class="input invalid" id="gw-port" value="9090" /><span class="error-text">端口已被占用，请改用 9091 等空闲端口</span></div>
    </div></div>`)}`;
  const headActions = running
    ? `<button class="btn" data-action="gateway-restart">${icon('refresh')}重启</button><button class="btn btn-danger" data-action="gateway-stop">${icon('stop')}停止</button>`
    : `<button class="btn btn-primary" data-action="gateway-start" ${state.gatewayBusy ? 'disabled' : ''}>${icon(state.gatewayBusy ? 'spinner' : 'play', state.gatewayBusy ? 'spin' : '')}${state.gatewayBusy ? '启动中…' : '启动网关'}</button>`;
  const chip = (url, enabled = true) => `<div class="endpoint-row"><span class="name">BASE URL</span><span class="url" style="${enabled ? '' : 'opacity:.45'}">${esc(url)}</span><button class="btn btn-sm btn-ghost" data-action="copy" data-copy="${esc(url)}" ${enabled ? '' : 'disabled'}>${icon('copy')}复制</button></div>`;
  const endpoint = (name, path) => `<div class="endpoint-row"><span class="name">${name}</span><span class="url" style="${running ? '' : 'opacity:.45'}">http://127.0.0.1:9090${path}</span><button class="btn btn-sm btn-ghost" data-action="copy" data-copy="http://127.0.0.1:9090${path}" ${running ? '' : 'disabled'}>${icon('copy')}复制</button></div>`;
  const adv = state.open.gatewayAdv;
  const toggle = (key, label, desc) => `<div class="settings-row"><div class="info"><div class="t">${esc(label)}</div><div class="d">${esc(desc)}</div></div><button class="toggle ${state.settings[key] ? 'on' : ''}" role="switch" aria-checked="${state.settings[key] ? 'true' : 'false'}" aria-label="${esc(label)}" data-action="setting-toggle" data-key="${key}"></button></div>`;
  return pageHead('网关', '本机 OpenAI / Anthropic 兼容代理。所有网关运行与行为配置只在这里维护。', headActions) + `
    <div class="panel"><div class="panel-body">
      <div class="row" style="gap:12px;flex-wrap:wrap">
        ${statusDot(running ? 'ok pulse' : '')}
        <div><div class="strong" style="font-size:14px">${running ? '网关运行中' : '网关未启动'}</div><div class="hint">${running ? '已运行 02:14:07 · 活跃供应商 DeepSeek · 路由 Codex Default' : '启动后客户端可通过下方端点访问模型。'}</div></div>
        <div class="spacer"></div>
        <div class="kv" style="grid-template-columns:auto auto;gap:4px 8px"><dt>监听</dt><dd class="mono">127.0.0.1:9090</dd></div>
      </div>
    </div></div>
    <div style="height:12px"></div>
    ${panel('连接端点', `<div class="panel-body flush">${chip('http://127.0.0.1:9090/v1')}${endpoint('CHAT', '/v1/chat/completions')}${endpoint('RESPONSES', '/v1/responses')}${endpoint('MESSAGES', '/v1/messages')}</div>`, running ? '<span class="status ok"><span class="dot ok"></span>可访问</span>' : '<span class="hint">启动后可用</span>')}
    <div style="height:12px"></div>
    ${panel('运行配置', `<div class="panel-body">
      <div class="form-grid">
        <div class="field"><label for="gw-host2">监听地址</label><input class="input" id="gw-host2" value="127.0.0.1" /><span class="desc">改为 0.0.0.0 会暴露给局域网，仅在本机需要时使用。</span></div>
        <div class="field"><label for="gw-port2">端口</label><input class="input" id="gw-port2" value="9090" /></div>
        <div class="field"><label for="gw-in">输入协议</label><select class="select" id="gw-in"><option>OpenAI Responses</option><option>Anthropic Messages</option><option>OpenAI Chat Completions</option></select></div>
        <div class="field"><label for="gw-out">输出协议</label><select class="select" id="gw-out"><option>OpenAI Chat Completions</option><option>OpenAI Responses</option><option>Anthropic Messages</option></select></div>
        <div class="field"><label for="gw-ret">日志保留</label><select class="select" id="gw-ret"><option>7 天</option><option selected>14 天</option><option>30 天</option><option>90 天</option></select></div>
        <div class="field"><label for="gw-limit">请求体上限（MB）</label><input class="input" id="gw-limit" value="32" /><span class="desc">保存后重启网关生效。</span></div>
      </div>
      <div class="settings-row" style="margin-top:4px"><div class="info"><div class="t">随应用自动启动网关</div><div class="d">登录后打开 MuxLayer 时自动启动；这里与设置页不再重复提供此开关。</div></div><button class="toggle ${state.settings.autoLaunch ? 'on' : ''}" data-action="setting-toggle" data-key="autoLaunch" role="switch" aria-checked="${state.settings.autoLaunch}"></button></div>
      <div class="row" style="justify-content:flex-end;margin-top:10px;border-top:1px solid var(--border);padding-top:12px"><span class="hint" style="margin-right:auto">更改监听地址、端口或协议后需要重启网关。</span><button class="btn btn-primary" data-action="gateway-save"${state.gatewayBusy === 'saving' ? ' disabled' : ''}>${icon(state.gatewayBusy === 'saving' ? 'spinner' : 'check', state.gatewayBusy === 'saving' ? 'spin' : '')}${state.gatewayBusy === 'saving' ? '保存中…' : '保存配置'}</button></div>
    </div>`)}
    <div style="height:12px"></div>
    <div class="panel">
      <button class="panel-head" style="width:100%;border:0;border-bottom:${adv ? '1px solid var(--border)' : '0'};background:transparent;text-align:left" data-action="toggle-open" data-key="gatewayAdv" aria-expanded="${adv}">
        ${icon(adv ? 'chevronDown' : 'chevronRight')}<h2>高级行为</h2><span class="meta">成本与预算 · 自动压缩 · 请求优化 · 保持唤醒 · 出站代理</span>
        <div class="right">${state.settings.budgetEnabled ? skillTag('预算拦截已开启', 'warn') : '<span class="hint">全部关闭</span>'}</div>
      </button>
      ${adv ? `<div class="panel-body">
        <div class="section"><div class="section-title">成本控制</div>
          ${toggle('costAlertEnabled', '今日花费提醒', '达到阈值时提示，不拦截请求。')}
          ${toggle('budgetEnabled', '每日预算上限', '超过阈值后按下方策略处理（响应返回 402/429，而不是 5xx）。')}
          <div class="row" style="margin-top:8px;gap:10px"><span class="field-label">日预算 (USD)</span><input class="input" style="width:110px" value="10.00" /><span class="field-label">超预算策略</span><select class="select" style="width:160px"><option>拦截请求</option><option>仅提醒</option><option>切换最便宜路由</option></select></div>
        </div>
        <div class="section"><div class="section-title">长会话与上下文</div>
          ${toggle('autoCompact', '自动压缩长上下文', '历史占用达到阈值时生成摘要；默认关闭，旧库需确认后开启。')}
          <div class="row" style="margin-top:8px;gap:10px"><span class="field-label">触发阈值</span><input class="input" style="width:90px" value="85" /><span class="hint">% 上下文窗口</span></div>
        </div>
        <div class="section"><div class="section-title">请求优化（Refiner）</div>
          ${toggle('refinerBody', '请求字段过滤', '移除上游不支持的字段，降低 400 概率。')}
          ${toggle('refinerThinking', '推理参数校正', '按模型能力校正 reasoning 参数。')}
          ${toggle('refinerError', '错误响应归一', '把上游错误映射为一致的格式。')}
          ${toggle('refinerProbe', '主动健康探测', '定期探测供应商可用性并更新冷却状态。')}
        </div>
        <div class="section"><div class="section-title">保持唤醒与出站代理</div>
          ${toggle('wakeEnabled', '防休眠', 'AI 请求运行期间阻止系统休眠。')}
          ${toggle('proxyEnabled', '出站 HTTP 代理', '访问上游时走指定代理；回环地址直连。')}
        </div>
      </div>` : ''}
    </div>
    <p class="hint" style="margin:10px 2px 0">路由规则与供应商顺序在 <button class="btn btn-sm btn-ghost" data-action="goto" data-page="routes">路由 ${icon('arrowRight')}</button> 管理；健康检查在 <button class="btn btn-sm btn-ghost" data-action="goto" data-page="diagnostics">诊断 ${icon('arrowRight')}</button>。</p>`;
}

function pageLogs() {
  if (state.mode === 'loading') return pageHead('日志与用量', '请求排查、会话聚合与成本分析。') + skeletonPage();
  if (state.mode === 'error') return pageHead('日志与用量', '请求排查、会话聚合与成本分析。') + errorPanel('无法读取请求日志', '查询失败，当前筛选未丢失；可重试或稍后刷新。');
  const tab = state.logTab;
  const tabs = `<div class="tabs">
    ${[['requests', '请求', '38'], ['sessions', '会话', '3'], ['usage', '用量与成本', '']].map(([id, label, count]) =>
      `<button class="tab ${tab === id ? 'on' : ''}" data-action="log-tab" data-tab="${id}">${label}${count ? `<span class="count">${count}</span>` : ''}</button>`).join('')}
  </div>`;
  const actions = `<button class="btn" data-action="log-sync">${icon('refresh')}同步日志</button><button class="btn btn-ghost" data-action="log-clear-open">${icon('trash')}清除日志</button>`;
  if (state.mode === 'empty') return pageHead('日志与用量', '请求排查、会话聚合与成本分析。', actions) + tabs + stateBlock('list', '还没有请求日志', '启动网关并发送一次请求，或在「同步日志」中导入 Claude Code / Codex 会话记录。', `<button class="btn" data-action="log-sync">${icon('refresh')}同步日志</button><button class="btn btn-primary" data-action="goto" data-page="gateway">启动网关</button>`);
  let body = '';
  if (tab === 'requests') {
    const q = (state.logSearch || '').toLowerCase();
    const filtered = state.logs.filter((l) => {
      const statusOk = state.logStatus === 'all' || (state.logStatus === 'ok' && l.status < 400) || (state.logStatus === 'err' && l.status >= 400);
      const text = `${l.model} ${l.provider} ${l.route} ${l.client} ${l.profile} ${l.id}`.toLowerCase();
      return statusOk && (!q || text.includes(q));
    });
    const rows = filtered.map((l) => {
      const ok = l.status < 400;
      return `<tr class="clickable" data-action="log-open" data-id="${l.id}">
        <td class="mono" style="white-space:nowrap">${esc(l.time)}</td>
        <td><span class="log-status ${ok ? 'ok' : 'err'}">${l.status}</span></td>
        <td><div>${esc(l.model)}</div><div class="sub">${esc(l.provider)}</div></td>
        <td><div>${esc(l.route)}</div><div class="sub">${esc(l.client)}${l.source !== 'gateway' ? ` · ${l.source}` : ''}</div></td>
        <td class="num mono">${esc(l.latency)}</td>
        <td class="num mono">${esc(l.din)} / ${esc(l.dout)}</td>
        <td class="num mono">${esc(l.cost)}</td>
      </tr>`;
    }).join('');
    const errCount = filtered.filter((l) => l.status >= 400).length;
    body = `
      <div class="row wrap" style="margin-bottom:10px;gap:8px">
        <div class="search-box" style="width:220px">${icon('search')}<input class="input" data-input="log-search" placeholder="搜索模型、供应商、客户端…" value="${esc(state.logSearch)}" /></div>
        <span class="segmented">
          <button class="${state.logStatus === 'all' ? 'on' : ''}" data-action="log-status" data-status="all">全部</button>
          <button class="${state.logStatus === 'ok' ? 'on' : ''}" data-action="log-status" data-status="ok">成功</button>
          <button class="${state.logStatus === 'err' ? 'on' : ''}" data-action="log-status" data-status="err">失败</button>
        </span>
        <button class="btn">${icon('filter')}筛选 (0)</button>
        <div class="spacer"></div>
        <span class="hint">当前筛选：${filtered.length} 条 · 失败 ${errCount} · 平均延迟 2.0s · 费用 $0.48</span>
      </div>
      <div class="panel"><div class="table-wrap"><table class="table">
        <thead><tr><th>时间</th><th>状态</th><th>模型 / 供应商</th><th>路由 / 客户端</th><th class="num">延迟</th><th class="num">输入 / 输出 Token</th><th class="num">成本</th></tr></thead>
        <tbody>${rows || `<tr><td colspan="7"><div class="state"><div class="title">没有匹配的请求</div><div class="desc">尝试清除搜索词或状态筛选。</div><div class="actions"><button class="btn" data-action="log-clear-filter">清除筛选</button></div></div></td></tr>`}</tbody>
      </table></div>
      <div class="row" style="padding:9px 12px;border-top:1px solid var(--border)"><span class="hint">显示 1–${filtered.length} / 38 条</span><div class="spacer"></div><button class="btn btn-sm" disabled>上一页</button><button class="btn btn-sm">下一页</button></div></div>
      <p class="hint" style="margin:8px 2px 0">点击任意请求查看详情；筛选状态与 URL 同步，可刷新恢复。</p>`;
  } else if (tab === 'sessions') {
    body = `<div class="panel">${state.logs.slice(0, 3).map((l, i) => `<div class="list-row"><div class="main"><div class="title">${i === 0 ? '修复网关发布检查' : i === 1 ? '重构鉴权中间件' : '排查 DeepSeek 工具冲突'}</div><div class="sub mono">${esc(l.id.replace('req_', 'session-'))} · ${esc(l.client)} · ${esc(l.model)}</div></div><div class="row" style="gap:14px;font-size:12px"><span>${3 - i} 次请求</span><span class="mono">${(12800 - i * 2400).toLocaleString()} tokens</span><span class="mono">$${(0.12 - i * 0.03).toFixed(2)}</span><button class="btn btn-sm" data-action="log-open" data-id="${l.id}">查看请求</button></div></div>`).join('')}</div>`;
  } else {
    const bars = [38, 55, 47, 70, 62, 84, 92].map((v, i) => {
      return `<div class="bar-col"><div class="bar" style="height:${v}%"><div class="err" style="height:${i % 3 === 1 ? 12 : 0}%"></div></div><span class="day">${['12-09', '12-10', '12-11', '12-12', '12-13', '12-14', '12-15'][i]}</span></div>`;
    }).join('');
    const costRows = [['deepseek-chat', 2.84, 142], ['gpt-5.2', 4.36, 86], ['claude-opus-4-5', 1.92, 31], ['kimi-k2-thinking', 0.64, 19]];
    const max = Math.max(...costRows.map((r) => r[1]));
    body = `
      <div class="row" style="margin-bottom:10px"><span class="hint">统计范围：近 7 天 · 仅已定价模型计入费用 · 来源为网关日志</span><div class="spacer"></div><span class="segmented"><button class="on">7 天</button><button>14 天</button><button>30 天</button></span></div>
      <div style="display:grid;grid-template-columns:minmax(0,1.4fr) minmax(0,1fr);gap:12px">
        ${panel('流量趋势', `<div class="panel-body"><div class="row" style="margin-bottom:4px"><span class="strong" style="font-size:16px">388 次请求</span><span class="hint">· 失败 9 次 · 成功率 97.7%</span><div class="spacer"></div><span class="legend"><span><i style="background:var(--accent)"></i>成功</span><span><i style="background:var(--danger)"></i>错误</span></span></div><div class="bars" style="height:120px">${bars}</div></div>`)}
        ${panel('供应商成本', `<div class="panel-body"><div class="strong" style="font-size:16px">$9.76</div><div class="hint" style="margin-bottom:10px">近 7 天已定价模型费用</div>${costRows.map(([m, c, n]) => `<div class="row" style="margin-top:8px;font-size:12px"><span class="mono" style="width:124px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${m}</span><div style="flex:1;height:6px;background:var(--surface-2);border-radius:3px;overflow:hidden"><div style="width:${(c / max) * 100}%;height:100%;background:var(--accent);opacity:.75"></div></div><span class="hint" style="width:34px;text-align:right">${n}</span><span class="mono" style="width:48px;text-align:right">$${c.toFixed(2)}</span></div>`).join('')}</div>`)}
      </div>
      <div style="height:12px"></div>
      ${panel('按路由配置', `<div class="table-wrap"><table class="table"><thead><tr><th>路由配置</th><th class="num">请求</th><th class="num">成功率</th><th class="num">平均延迟</th><th class="num">费用</th></tr></thead><tbody>${state.routes.map((r) => `<tr><td>${esc(r.name)}<span class="sub"> · ${esc(r.protocolLabel)}</span></td><td class="num">${r.stats.req}</td><td class="num">${r.stats.success}</td><td class="num">${r.stats.latency}</td><td class="num mono">${r.stats.cost}</td></tr>`).join('')}</tbody></table></div>`)}`;
  }
  return pageHead('日志与用量', '请求排查、会话聚合与成本分析。原概览页的数据分析已并入此处，避免重复入口。', actions) + tabs + body;
}

function pageSessions() {
  if (state.mode === 'loading') return pageHead('会话', '浏览本机 CodeLeveler / Claude Code / Codex 会话；CodeLeveler 会话可直接接管执行。') + skeletonPage();
  if (state.mode === 'error') return pageHead('会话', '浏览本机 CodeLeveler / Claude Code / Codex 会话；CodeLeveler 会话可直接接管执行。') + errorPanel('无法读取会话列表', '会话存储访问失败。列表为空不代表没有历史会话。');
  const headActions = `<button class="btn" data-action="session-refresh">${icon('refresh')}刷新</button><button class="btn btn-primary" data-action="open-session-new">${icon('plus')}新建会话</button>`;
  if (state.mode === 'empty') {
    return pageHead('会话', '浏览本机 CodeLeveler / Claude Code / Codex 会话；CodeLeveler 会话可直接接管执行。', headActions) + stateBlock('message', '还没有可显示的会话', 'MuxLayer 会查找本机已有的 CodeLeveler、Claude Code 与 Codex 历史。未找到目录时不会启动任何 Agent。',
      `<button class="btn" data-action="goto" data-page="clients">查看客户端接入</button><button class="btn btn-ghost" data-action="toast" data-msg="添加自定义 socket（原型演示）">添加自定义 socket</button>`) +
      `<div style="height:12px"></div><div class="callout">${icon('info')}<div><div class="title">已检查的目录</div><div class="body">Claude Code：~/.claude/projects（未找到）；Codex：~/.codex/sessions（未找到）；CodeLeveler：未发现在线 Runtime。</div></div></div>`;
  }
  const running = state.mode === 'running';
  const filter = state.sessionFilter;
  const sessions = state.sessions.filter((s) => filter === 'all' || s.agent === filter);
  const selected = sessions.find((s) => s.id === state.selectedSession) || sessions[0];
  const list = `<div class="session-list">
    <div class="panel-head" style="padding:9px 10px"><div class="segmented">
      ${[['all', '全部'], ['CodeLeveler', 'CodeLeveler'], ['Claude Code', 'Claude Code'], ['Codex', 'Codex']].map(([v, l]) => `<button class="${filter === v ? 'on' : ''}" data-action="session-filter" data-filter="${v}">${l}</button>`).join('')}
    </div></div>
    ${sessions.map((s) => {
      const live = running && s.id === 's1';
      const st = live ? '运行中' : s.status === 'done' ? '已完成' : s.id === 's2' ? '空闲' : '历史记录';
      return `<button class="list-row ${selected && s.id === selected.id ? 'selected' : ''}" style="width:100%;border:0;background:${selected && s.id === selected.id ? 'var(--accent-soft)' : 'transparent'};text-align:left" data-action="session-select" data-id="${s.id}">
        <div class="main"><div class="title">${esc(s.title)}</div><div class="sub">${esc(s.agent)} · ${esc(s.project)}</div><div class="sub">${esc(s.updated)}</div></div>
        <span class="tag ${live ? 'ok' : ''}">${live ? `<span class="dot ok pulse" style="width:5px;height:5px"></span>` : ''}${st}</span>
      </button>`;
    }).join('')}
  </div>`;
  if (!selected) return pageHead('会话', '浏览本机 CodeLeveler / Claude Code / Codex 会话；CodeLeveler 会话可直接接管执行。', headActions) + `<div class="panel">${list}</div>`;
  const isLive = running && selected.id === 's1';
  const msgs = selected.messages.map((m) => `<div class="msg ${m.who === 'user' ? 'user' : 'assistant'}"><div class="who">${m.who === 'user' ? '你' : selected.agent}</div><div>${esc(m.text)}</div>${m.tool ? `<div class="code" style="margin-top:6px;padding:5px 7px">${esc(m.tool)}</div>` : ''}</div>`).join('');
  const approval = isLive && !state.approvalResolved
    ? `<div class="approval-bar">${icon('alert')}<div style="flex:1"><div class="strong" style="font-size:12px">需要审批：删除 /tmp/release-check.tmp</div><div class="hint">CodeLeveler 正在等待你的决定；拒绝不会中断会话。</div></div><button class="btn btn-sm" data-action="session-approve" data-decision="deny">拒绝</button><button class="btn btn-sm btn-primary" data-action="session-approve" data-decision="approve">批准一次</button></div>`
    : isLive && state.approvalResolved ? `<div class="approval-bar" style="background:var(--success-soft)">${icon('check')}<div style="flex:1"><div class="strong" style="font-size:12px">已${state.approvalResolved === 'approve' ? '批准' : '拒绝'}该操作</div><div class="hint">决定已发送到 CodeLeveler，会话继续执行。</div></div></div>` : '';
  const detail = `<div class="session-detail">
    <div class="panel-head">
      <div style="min-width:0"><div class="row" style="gap:8px"><h2 style="font-size:14px">${esc(selected.title)}</h2>${isLive ? skillTag('运行中', 'ok') : skillTag(selected.status === 'done' ? '已完成' : '历史记录')}</div><div class="hint truncate">${esc(selected.agent)} · ${esc(selected.project)} · ${esc(selected.id)}</div></div>
      <div class="right">${isLive ? `<button class="btn btn-sm btn-danger" data-action="session-stop">${icon('stop')}停止</button>` : `<button class="btn btn-sm" data-action="toast" data-msg="继续任务：已打开历史会话（原型演示）">继续任务</button>`}</div>
    </div>
    ${isLive ? `<div style="padding:8px 14px;border-bottom:1px solid var(--border);font-size:12px;color:var(--text-2);display:flex;gap:14px"><span class="status ok"><span class="dot ok"></span>Runtime 在线</span><span>计划：3 步 · 第 2 步进行中</span><span>最近同步 1s 前</span></div>` : ''}
    <div class="session-messages">${msgs}${isLive && state.approvalResolved ? `<div class="msg assistant"><div class="who">${esc(selected.agent)}</div><div>${state.approvalResolved === 'approve' ? '已删除临时文件，继续运行发布检查…' : '已跳过删除操作，继续运行其他检查…'}</div></div>` : ''}</div>
    ${approval}
    <div class="session-compose">
      <input class="input" placeholder="${isLive ? '输入指令或补充（Steer）…' : '历史会话：发送前需要恢复运行时（原型演示）'}" ${isLive ? '' : 'disabled'} />
      <button class="btn btn-primary" data-action="${isLive ? 'session-send' : 'toast'}" data-msg="历史会话只读；需要继续时先恢复运行时" ${isLive ? '' : 'disabled'}>${icon('arrowRight')}发送</button>
    </div>
  </div>`;
  return pageHead('会话', '浏览本机 CodeLeveler / Claude Code / Codex 会话；CodeLeveler 会话可直接接管执行。', headActions) + `
    <div class="row wrap" style="margin-bottom:10px;gap:8px">
      <div class="search-box" style="width:240px">${icon('search')}<input class="input" placeholder="搜索标题或摘要" /></div>
      <select class="select" style="width:160px"><option>全部项目</option><option>/workspace/AgentGate</option><option>/workspace/api-gateway</option></select>
      <div class="spacer"></div><span class="hint">本机发现 3 个会话 · 1 个在线 Runtime</span>
    </div>
    <div class="session-layout">${list}${detail}</div>`;
}

function pageClients() {
  if (state.mode === 'loading') return pageHead('客户端', '把本地 AI 编程客户端接入 MuxLayer，并验证链路。') + skeletonPage();
  if (state.mode === 'error') return pageHead('客户端', '把本地 AI 编程客户端接入 MuxLayer，并验证链路。') + errorPanel('客户端探测失败', '无法检测本机客户端与配置文件；这不代表客户端未安装。');
  const running = gatewayRunning();
  if (state.mode === 'empty') return pageHead('客户端', '把本地 AI 编程客户端接入 MuxLayer，并验证链路。', `<button class="btn" data-action="toast" data-msg="重新检测完成（原型演示）">${icon('refresh')}重新检测</button>`) + stateBlock('monitor', '没有检测到任何编码客户端', '安装 Codex、Claude Code 等客户端后重新检测，或查看接入文档。', `<button class="btn" data-action="reset-mode">${icon('refresh')}重新检测</button><button class="btn" data-action="toast" data-msg="打开接入文档（原型演示）">${icon('external')}接入文档</button>`);
  const applied = Object.values(state.clientApplied).filter(Boolean).length;
  const client = state.clients.find((c) => c.id === state.selectedClient) || state.clients[0];
  const isApplied = !!state.clientApplied[client.id];
  const list = state.clients.map((c) => {
    const st = state.clientApplied[c.id] ? '已接入' : c.status === 'detected' ? '已检测' : '未配置';
    return `<button class="list-row ${c.id === client.id ? 'selected' : ''}" style="width:100%;border:0;background:${c.id === client.id ? 'var(--accent-soft)' : 'transparent'};text-align:left" data-action="client-select" data-id="${c.id}">
      <div class="client-item"><div class="client-avatar">${esc(c.mark)}</div><div style="min-width:0"><div class="title">${esc(c.name)}</div><div class="sub">${st}</div></div></div>
    </button>`;
  }).join('');
  const callout = running
    ? `<div class="callout"><span class="dot ok"></span><div style="flex:1"><div class="title">网关运行中 · 127.0.0.1:9090</div><div class="body">已接入客户端现在可以发送请求。</div></div></div>`
    : `<div class="callout warn">${icon('alert')}<div style="flex:1"><div class="title">网关未启动</div><div class="body">可以提前写入客户端配置，但请求会失败；启动网关后立即生效。</div></div><button class="btn btn-primary btn-sm" data-action="gateway-start">${icon('play')}启动网关</button></div>`;
  return pageHead('客户端', '把本地 AI 编程客户端接入 MuxLayer，并验证链路。', `<button class="btn" data-action="client-test-connection">${icon('pulse')}测试连接</button>`) + callout + `
    <div style="height:12px"></div>
    <div class="client-layout">
      <div class="client-list">
        <div class="row" style="padding:6px 8px 8px;justify-content:space-between;font-size:11px;color:var(--text-3)"><span>客户端</span><span>已接入 ${applied}/10</span></div>
        ${list}
      </div>
      <div style="padding:16px;min-width:0">
        <div class="row" style="align-items:flex-start;gap:12px">
          <div class="client-avatar" style="width:34px;height:34px;border-radius:8px;font-size:13px">${esc(client.mark)}</div>
          <div style="min-width:0"><div class="row" style="gap:8px"><h2 style="margin:0;font-size:16px">${esc(client.name)}</h2>${isApplied ? skillTag('已接入', 'ok') : client.status === 'detected' ? skillTag('已检测', 'warn') : skillTag('未配置')}</div><div class="hint">${esc(client.desc)}</div></div>
          <div class="spacer"></div>
          <div class="row wrap" style="justify-content:flex-end">
            <button class="btn btn-primary" data-action="client-apply-open" data-id="${client.id}">${icon('zap')}应用配置</button>
            ${isApplied ? `<button class="btn" data-action="client-toggle-profile" data-id="${client.id}">${icon('refresh')}切换回官方</button>` : ''}
            <button class="btn" data-action="toast" data-msg="已打开配置文件（原型演示）">${icon('folder')}打开配置</button>
            <button class="btn btn-ghost" data-action="toast" data-msg="配置历史：3 条快照（原型演示）">${icon('clock')}历史</button>
          </div>
        </div>
        <div class="panel" style="margin-top:14px"><div class="panel-body">
          <div class="form-grid" style="gap:14px">
            <div><div class="hint">配置文件</div><div class="mono" style="margin-top:2px">${esc(client.path)}</div></div>
            <div><div class="hint">当前供应商</div><div style="margin-top:2px">${isApplied ? 'DeepSeek · deepseek-chat' : '未写入'}</div></div>
            <div><div class="hint">认证状态</div><div style="margin-top:2px">${isApplied ? '已写入 MuxLayer 令牌（原密钥已备份）' : '未配置'}</div></div>
            <div><div class="hint">进程检测</div><div style="margin-top:2px">${client.status === 'applied' ? '未运行 · 应用配置后启动即可' : '未检测到运行进程'}</div></div>
          </div>
          <div class="section" style="margin-top:12px"><div class="section-title">连接链路</div>
            <div class="row wrap" style="gap:10px;font-size:12px">
              <span class="status ${isApplied ? 'ok' : ''}"><span class="dot ${isApplied ? 'ok' : ''}"></span>配置${isApplied ? '已写入' : '未写入'}</span>${icon('chevronRight')}
              <span class="status ${running ? 'ok' : ''}"><span class="dot ${running ? 'ok' : ''}"></span>网关${running ? '运行中' : '未启动'}</span>${icon('chevronRight')}
              <span class="status ok"><span class="dot ok"></span>供应商 DeepSeek 可用</span>${icon('chevronRight')}
              <span class="status"><span class="dot"></span>客户端进程未运行</span>
            </div>
          </div>
        </div></div>
        <p class="hint" style="margin:10px 2px 0">应用配置会写入 ${esc(client.path)}，并把原始密钥备份到本地历史，可随时回滚。${client.id === 'gemini' ? ' Gemini CLI 通过环境变量读取配置，不支持协议转换提示。' : ''}</p>
      </div>
    </div>`;
}

function pageAgentGateway() {
  if (state.mode === 'loading') return pageHead('Agent Gateway', '让 CodeLeveler / Pi 通过 MCP 调用本机 Codex 与 Claude Code。') + skeletonPage();
  if (state.mode === 'error') return pageHead('Agent Gateway', '让 CodeLeveler / Pi 通过 MCP 调用本机 Codex 与 Claude Code。') + errorPanel('无法读取 Agent Gateway 状态', 'Agent 服务状态接口返回错误。错误信息已保留用于诊断，不会显示为“未配置”。');
  const headActions = `<button class="btn" data-action="toast" data-msg="重新检测完成（原型演示）">${icon('refresh')}重新检测</button>`;
  if (state.mode === 'empty') return pageHead('Agent Gateway', '让 CodeLeveler / Pi 通过 MCP 调用本机 Codex 与 Claude Code。', headActions) + `
    <div class="callout warn">${icon('alert')}<div style="flex:1"><div class="title">未检测到 Codex 或 Claude Code CLI</div><div class="body">请先安装任一 CLI，或手动指定可执行文件路径。未安装不影响模型网关使用。</div></div><button class="btn btn-sm" data-action="toast" data-msg="已展开 CLI 路径设置（原型演示）">手动设置路径</button></div>
    <div style="height:12px"></div>${stateBlock('bot', '还没有可用的 Agent', '安装 Codex 或 Claude Code 后，回到这里测试连接并写入 MCP 配置。', `<button class="btn btn-primary" data-action="toast" data-msg="打开安装文档（原型演示）">${icon('external')}查看安装说明</button>`)}`;
  const running = state.mode === 'running';
  const tested = state.modal === 'agw-tested' || running;
  const statusChip = running ? `<span class="status ok"><span class="dot ok"></span>Agent 服务运行中 2.0.13 · 活跃任务 1</span>` : `<span class="status ok"><span class="dot ok"></span>Agent 服务运行中 2.0.13</span>`;
  const step1 = `<div class="section">
    <div class="section-title">① 选择可用 Agent</div>
    <p class="hint" style="margin:0 0 8px">检测到 CLI 不等于可用；测试连接会发送一次真实只读请求，可能产生少量费用。</p>
    ${[['Codex', 'OpenAI Native · codex 0.162.1', tested ? 'ok' : 'warn', tested ? '已通过测试' : '需要测试', '~/.codex', tested ? '只读测试成功（842ms）' : '检测到 CLI，但尚未验证认证与模型。'], ['Claude Code', 'Anthropic · 未配置模型', 'warn', '未配置', '~/.claude', '尚未配置模型或认证。先完成 Claude Code 登录或 API 配置。']].map(([name, sub, cls, tag, path, desc]) => `
      <div class="priority-item" style="padding:10px 12px">
        <div style="flex:1;min-width:0"><div class="row" style="gap:8px"><span class="name" style="font-size:13px">${name}</span><span class="tag ${cls}">${tag}</span><span class="sub mono">${path}</span></div><div class="hint" style="margin-top:2px">${sub} · ${desc}</div></div>
        <button class="btn btn-sm" data-action="${name === 'Codex' ? 'agw-test-agent' : 'toast'}" data-msg="Claude Code 未配置模型，无法测试（原型演示）">${icon('pulse')}测试连接</button>
        <button class="btn btn-sm btn-ghost" data-action="toast" data-msg="编辑可执行文件路径（原型演示）">${icon('edit')}路径</button>
      </div>`).join('')}
  </div>`;
  const configured = state.mcpConfigured || false;
  const step2 = `<div class="section">
    <div class="section-title">② 连接到你的应用</div>
    <p class="hint" style="margin:0 0 8px">把 MuxLayer MCP 配置写入 CodeLeveler 或 Pi。MCP 服务器清单在「指令与扩展 → MCP」中统一管理。</p>
    ${[['CodeLeveler', configured ? 'ok' : 'warn', configured ? '已配置' : '未配置', '~/.leveler/mcp.json'], ['Pi Agent', 'warn', '未配置', '~/.pi/mcp.json']].map(([name, cls, tag, path]) => `
      <div class="priority-item" style="padding:10px 12px">
        <div style="flex:1;min-width:0"><div class="row" style="gap:8px"><span class="name" style="font-size:13px">${name}</span><span class="tag ${cls}">${name === 'CodeLeveler' && configured ? '已配置' : tag}</span><span class="sub mono">${path}</span></div></div>
        <button class="btn btn-sm btn-primary" data-action="agw-config-mcp" data-id="${name}">${icon('plug')}配置 MCP</button>
        <button class="btn btn-sm btn-ghost" data-action="toast" data-msg="已复制 MCP 配置片段（原型演示）">${icon('copy')}复制配置</button>
        ${name === 'CodeLeveler' && configured ? `<button class="btn btn-sm btn-ghost" data-action="agw-remove-mcp" data-id="${name}">移除</button>` : ''}
      </div>`).join('')}
    <p class="hint" style="margin:8px 0 0"><button class="btn btn-sm btn-ghost" data-action="goto" data-page="extensions" data-tab="mcp">管理 MCP 服务器 ${icon('arrowRight')}</button></p>
  </div>`;
  const step3 = `<div class="section">
    <div class="section-title">③ 开始使用</div>
    ${tested ? `<div class="callout">${icon('terminal')}<div style="flex:1"><div class="title">在 Codex 中调用 Agent</div><div class="body mono" style="margin-top:4px">使用 CodeLeveler 运行发布检查，并汇总未通过的检查项。</div></div><button class="btn btn-sm" data-action="copy" data-copy="使用 CodeLeveler 运行发布检查，并汇总未通过的检查项。">${icon('copy')}复制指令</button></div>`
      : `<p class="hint" style="margin:0">还没有通过验证的 Agent。先完成第 ① 步的测试连接。</p>`}
  </div>`;
  const adv = state.open.agwAdv;
  return pageHead('Agent Gateway', '让 CodeLeveler / Pi 通过 MCP 调用本机 Codex 与 Claude Code。', headActions) + `
    <div class="panel"><div class="panel-body">
      <div class="row wrap" style="gap:10px">${statusChip}<div class="spacer"></div>
        ${running ? `<button class="btn btn-sm" data-action="agw-restart-service">${icon('refresh')}重启</button><button class="btn btn-sm btn-danger" data-action="agw-stop-service">${icon('stop')}停止</button>` : `<button class="btn btn-sm" data-action="agw-stop-service">${icon('stop')}停止</button><button class="btn btn-sm" data-action="agw-restart-service">${icon('refresh')}重启</button>`}
      </div>
      <div class="hint" style="margin-top:6px">Agent 服务负责在本机执行任务；关闭窗口不会中断正在运行的任务。${running ? ' 当前 1 个任务运行中，停止或重启会先确认。' : ''}</div>
    </div></div>
    <div style="height:12px"></div>
    ${panel('', `<div class="panel-body">${step1}${step2}${step3}</div>`)}
    <div style="height:12px"></div>
    <div class="panel"><button class="panel-head" style="width:100%;border:0;border-bottom:${adv ? '1px solid var(--border)' : '0'};background:transparent;text-align:left" data-action="toggle-open" data-key="agwAdv" aria-expanded="${adv}">${icon(adv ? 'chevronDown' : 'chevronRight')}<h2>高级设置与诊断</h2><span class="meta">服务开关、CLI 路径、诊断信息、自定义 MCP JSON</span></button>
      ${adv ? `<div class="panel-body">
        <div class="settings-row"><div class="info"><div class="t">Agent 服务随应用自动启动</div><div class="d">关闭后需要手动启动服务；任务进行中不会自动停止。</div></div><button class="toggle on" data-action="toast" data-msg="自动启动已切换（原型演示）"></button></div>
        <div class="section"><div class="section-title">CLI 路径</div><div class="row"><input class="input mono" style="max-width:360px" value="/opt/homebrew/bin/codex" /><button class="btn btn-sm">更改</button><span class="hint">留空使用 PATH 自动发现</span></div></div>
        <div class="section"><div class="section-title">自定义 MCP 配置</div><pre class="code">{
  "mcpServers": {
    "muxlayer": { "command": "agentgate-serve", "args": ["mcp-agent"] }
  }
}</pre></div>
      </div>` : ''}
    </div>`;
}

function pageExtensions() {
  if (state.mode === 'loading') return pageHead('指令与扩展', '管理全局指令、MCP 服务器与本地 Skills。') + skeletonPage();
  if (state.mode === 'error') return pageHead('指令与扩展', '管理全局指令、MCP 服务器与本地 Skills。') + errorPanel('无法读取扩展配置', '读取配置文件失败。页面没有把失败显示为“没有配置”。');
  const tab = state.tabs.ext;
  const tabs = `<div class="tabs">
    ${[['instructions', '全局指令', ''], ['mcp', 'MCP', String(state.mcpServers.length)], ['skills', '技能', String(state.skills.length)]].map(([id, label, count]) =>
      `<button class="tab ${tab === id ? 'on' : ''}" data-action="ext-tab" data-tab="${id}">${label}${count ? `<span class="count">${count}</span>` : ''}</button>`).join('')}
  </div>`;
  if (state.mode === 'empty') return pageHead('指令与扩展', '管理全局指令、MCP 服务器与本地 Skills。') + tabs + stateBlock(tab === 'mcp' ? 'plug' : tab === 'skills' ? 'book' : 'file', tab === 'mcp' ? '没有检测到 MCP 服务器' : tab === 'skills' ? '没有检测到本地技能' : '还没有全局指令', tab === 'mcp' ? '在 Codex 或 Claude Code 中配置 MCP server 后会在这里汇总；也可以手动添加。' : tab === 'skills' ? '把技能目录放进 ~/.claude/skills 等目录，或导入 .zip。' : '保存后会创建 ~/.claude/CLAUDE.md。', `<button class="btn btn-primary" data-action="${tab === 'mcp' ? 'open-mcp-add' : 'toast'}" data-msg="${tab === 'instructions' ? '开始编辑全局指令（原型演示）' : '导入（原型演示）'}">${icon('plus')}${tab === 'mcp' ? '添加 server' : tab === 'instructions' ? '新建指令' : '导入'}</button>`);
  if (tab === 'instructions') {
    const scope = state.instructionScope;
    return pageHead('指令与扩展', '管理全局指令、MCP 服务器与本地 Skills。') + tabs + `
      <div class="panel">
        <div class="panel-head">
          <div class="segmented">
            <button class="${scope === 'claude' ? 'on' : ''}" data-action="instr-scope" data-scope="claude">Claude · ~/.claude/CLAUDE.md</button>
            <button class="${scope === 'codex' ? 'on' : ''}" data-action="instr-scope" data-scope="codex">Codex · ~/.codex/AGENTS.md</button>
          </div>
          <div class="right">
            <button class="btn btn-sm" data-action="toast" data-msg="模板已应用（原型演示）">模板</button>
            <button class="btn btn-sm" data-action="toast" data-msg="已从磁盘重新载入（原型演示）">重新载入</button>
            <button class="btn btn-sm" data-action="toast" data-msg="备份面板：导入 / 导出（原型演示）">备份</button>
            <button class="btn btn-sm" data-action="toast" data-msg="历史快照可用（原型演示）">${icon('clock')}历史</button>
            <button class="btn btn-sm btn-primary" id="instr-save" data-action="instr-save" ${state.instructionsDirty ? '' : 'disabled'}>${icon('check')}保存</button>
          </div>
        </div>
        <div class="panel-body" style="padding:10px 14px;border-bottom:1px solid var(--border);display:flex;gap:10px;align-items:center">
          <span class="mono hint">${scope === 'claude' ? '~/.claude/CLAUDE.md' : '~/.codex/AGENTS.md'}</span>
          <span class="tag ${state.instructionsDirty ? 'warn' : 'ok'}" id="instr-status">${state.instructionsDirty ? '有未保存修改' : '已保存 · 1.2 KB'}</span>
          <span class="hint" style="margin-left:auto">Markdown 会原样被客户端读取；保存前自动创建历史快照</span>
        </div>
        <div class="panel-body" style="padding:0">
          <textarea class="textarea" data-input="instructions" style="border:0;border-radius:0;min-height:320px;font-family:var(--font-mono);font-size:12px;padding:14px;background:var(--surface)" spellcheck="false">${esc(state.instructionsText)}</textarea>
        </div>
      </div>`;
  }
  if (tab === 'mcp') {
    const q = (state.mcpQuery || '').toLowerCase();
    const servers = state.mcpServers.filter((s) => (!q || `${s.name} ${s.cmd} ${s.clients.join(' ')}`.toLowerCase().includes(q)) && (state.extFilter === 'all' || (state.extFilter === 'issues' && s.status !== 'valid') || s.clients.includes(state.extFilter)));
    return pageHead('指令与扩展', '管理全局指令、MCP 服务器与本地 Skills。', `<button class="btn btn-primary" data-action="open-mcp-add">${icon('plus')}添加 server</button>`) + tabs + `
      <div class="row wrap" style="margin-bottom:10px;gap:8px">
        <div class="search-box" style="width:240px">${icon('search')}<input class="input" data-input="mcp-search" placeholder="搜索名称、命令或客户端" value="${esc(state.mcpQuery)}" /></div>
        <span class="segmented">
          ${[['all', '全部'], ['issues', '仅问题'], ['Codex', 'Codex'], ['Claude Code', 'Claude Code']].map(([v, l]) => `<button class="${state.extFilter === v ? 'on' : ''}" data-action="mcp-filter" data-filter="${v}">${l}</button>`).join('')}
        </span>
        <div class="spacer"></div><span class="hint">${servers.length} 个 server · ${servers.filter((s) => s.status !== 'valid').length} 个问题</span>
      </div>
      ${servers.length ? `<div class="panel"><div class="table-wrap"><table class="table">
        <thead><tr><th>名称</th><th>客户端</th><th>命令</th><th>环境变量</th><th>状态</th><th></th></tr></thead>
        <tbody>${servers.map((s) => `<tr>
          <td><div class="strong">${esc(s.name)}</div>${s.note ? `<div class="sub" style="color:var(--warning)">${esc(s.note)}</div>` : ''}</td>
          <td><div class="row wrap">${s.clients.map((c) => skillTag(c, 'outline')).join('')}</div></td>
          <td class="mono" style="max-width:260px"><div class="truncate">${esc(s.cmd)}</div></td>
          <td><div class="row wrap">${s.env.length ? s.env.map((e) => skillTag(e)).join('') : '<span class="hint">无</span>'}</div></td>
          <td>${s.status === 'valid' ? skillTag('正常', 'ok') : skillTag('警告', 'warn')}</td>
          <td><div class="row" style="justify-content:flex-end;gap:2px">
            <button class="btn btn-sm btn-ghost btn-icon" title="编辑" aria-label="编辑" data-action="toast" data-msg="编辑 ${esc(s.name)}（原型演示）">${icon('edit')}</button>
            <button class="btn btn-sm btn-ghost btn-icon" title="同步到其他客户端" aria-label="同步" data-action="mcp-sync" data-id="${s.id}">${icon('refresh')}</button>
            <button class="btn btn-sm btn-ghost btn-icon" title="删除" aria-label="删除" data-action="mcp-delete" data-id="${s.id}">${icon('trash')}</button>
          </div></td>
        </tr>`).join('')}</tbody>
      </table></div></div><p class="hint" style="margin:8px 2px 0">删除或同步前会列出受影响的客户端，可选择从哪个客户端移除或同步到哪个目标。</p>`
      : stateBlock('search', '没有匹配的 MCP server', '清除搜索或筛选条件。', `<button class="btn" data-action="mcp-filter" data-filter="all">清除筛选</button>`)}`;
  }
  return pageHead('指令与扩展', '管理全局指令、MCP 服务器与本地 Skills。', `
    <span class="row" style="gap:6px"><span class="field-label">导入 .zip 目标</span><select class="select" style="width:120px"><option>Claude Code</option><option>Codex</option><option>OpenCode</option><option>Gemini CLI</option></select></span>
    <button class="btn" data-action="toast" data-msg="请选择 .zip 文件（原型演示）">${icon('upload')}导入 .zip</button>
    <button class="btn" data-action="toast" data-msg="已导出备份 JSON（原型演示）">${icon('download')}导出备份</button>
  `) + tabs + `
    <div class="panel">${state.skills.map((s) => `<div class="list-row">
      <div class="main"><div class="row" style="gap:8px"><span class="title">${esc(s.name)}</span>${skillTag(s.source, 'outline')}${s.enabled ? skillTag('已启用', 'ok') : skillTag('已禁用')}</div><div class="sub">${esc(s.desc)}</div></div>
      <button class="btn btn-sm" data-action="skill-toggle" data-id="${s.id}">${s.enabled ? '禁用' : '启用'}</button>
      <button class="btn btn-sm btn-ghost btn-icon" title="删除" aria-label="删除" data-action="skill-delete" data-id="${s.id}">${icon('trash')}</button>
    </div>`).join('')}</div>`;
}

function pageDiagnostics() {
  if (state.mode === 'loading') return pageHead('诊断', '一键检查网关、供应商、客户端与运行时环境。') + skeletonPage();
  if (state.mode === 'error') return pageHead('诊断', '一键检查网关、供应商、客户端与运行时环境。') + errorPanel('诊断执行失败', '自检过程中断，未覆盖的检查项不视为通过。');
  const actions = `<button class="btn" data-action="diag-export">${icon('download')}导出诊断包</button><button class="btn" data-action="toast" data-msg="已打开应用数据目录（原型演示）">${icon('folder')}打开数据目录</button><button class="btn btn-primary" data-action="diag-run" ${state.diagBusy ? 'disabled' : ''}>${icon(state.diagBusy ? 'spinner' : 'play', state.diagBusy ? 'spin' : '')}${state.diagBusy ? '自检中…' : '运行自检'}</button>`;
  if (state.mode === 'empty' || !state.diagRan) {
    return pageHead('诊断', '一键检查网关、供应商、客户端与运行时环境。', actions) + stateBlock('pulse', '还没有自检报告', '运行自检后会生成分组报告并保存在本机，离开页面后再次打开仍可查看。');
  }
  const running = gatewayRunning();
  const checks = [
    { group: '模型网关', items: [
      { name: '网关监听端口', ok: running, warn: !running, text: running ? '127.0.0.1:9090 可访问' : '网关未启动（非故障）', action: running ? '' : '去启动', page: 'gateway' },
      { name: '请求体上限与协议配置', ok: true, text: '32 MB · OpenAI Responses → Chat Completions' },
    ] },
    { group: '供应商', items: [
      { name: 'DeepSeek 连通性', ok: true, text: '探测通过 · 最近延迟 1.8s' },
      { name: 'Anthropic Claude 凭证', ok: false, warn: true, text: '最近探测返回 401 · api key invalid', hint: '更新 API Key 后重新测试。', action: '去处理', page: 'providers' },
    ] },
    { group: '客户端与扩展', items: [
      { name: 'Codex 配置', ok: true, text: '已写入 MuxLayer 配置，原始密钥已备份' },
      { name: 'Claude Code 配置', ok: true, text: '已写入 MCP 与网关配置' },
      { name: 'MCP 服务器 github', ok: false, warn: true, text: '环境变量 GITHUB_TOKEN 缺失', hint: '在 指令与扩展 → MCP 补充环境变量。', action: '去处理', page: 'extensions' },
    ] },
    { group: '存储与更新', items: [
      { name: '数据目录权限', ok: true, text: '0700 · 数据库 0600' },
      { name: '应用版本', ok: true, text: '2.0.13 · 更新检查正常' },
    ] },
  ];
  return pageHead('诊断', '一键检查网关、供应商、客户端与运行时环境。', actions) + `
    <div class="panel"><div class="panel-body">
      <div class="row wrap" style="gap:10px">
        ${skillTag('10 项检查', 'outline')}${skillTag('7 通过', 'ok')}${skillTag('2 警告', 'warn')}${skillTag('0 失败', '')}
        <span class="hint" style="margin-left:auto">上次自检：刚刚 · 报告已保存</span>
      </div>
    </div></div>
    <div style="height:12px"></div>
    ${checks.map((g) => panel(g.group, `<div>${g.items.map((it) => `<div class="list-row" style="align-items:flex-start">
      <span class="dot ${it.ok ? 'ok' : it.warn ? 'warn' : 'err'}" style="margin-top:5px"></span>
      <div class="main"><div class="title" style="font-size:12px">${esc(it.name)}</div><div class="sub" style="white-space:normal">${esc(it.text)}${it.hint ? ` · ${esc(it.hint)}` : ''}</div></div>
      ${it.action ? `<button class="btn btn-sm" data-action="goto" data-page="${it.page}">${it.action}</button>` : ''}
    </div>`).join('')}</div>`)).join('<div style="height:12px"></div>')}
    <p class="hint" style="margin:10px 2px 0">导出的诊断包默认包含最近 50 条脱敏日志；不包含 API Key 与令牌明文。</p>`;
}

function pageSettings() {
  if (state.mode === 'loading') return pageHead('设置', '外观、安全、数据、宠物与关于。', '') + skeletonPage();
  if (state.mode === 'error') return pageHead('设置', '外观、安全、数据、宠物与关于。') + errorPanel('部分设置读取失败', '失败的分类会独立显示错误与重试，不影响其他分类。');
  const tab = state.tabs.settings;
  const tabs = `<div class="tabs">${[['general', '通用', 'sliders'], ['security', '安全', 'shield'], ['data', '数据与价格', 'folder'], ['pet', '宠物', 'star'], ['about', '关于', 'info']].map(([id, label, ic]) =>
    `<button class="tab ${tab === id ? 'on' : ''}" data-action="settings-tab" data-tab="${id}">${label}</button>`).join('')}</div>`;
  const tgl = (key, label, desc) => `<div class="settings-row"><div class="info"><div class="t">${esc(label)}</div><div class="d">${esc(desc)}</div></div><button class="toggle ${state.settings[key] ? 'on' : ''}" role="switch" aria-checked="${state.settings[key] ? 'true' : 'false'}" aria-label="${esc(label)}" data-action="setting-toggle" data-key="${key}"></button></div>`;
  let body = '';
  if (tab === 'general') {
    body = `<div class="panel"><div class="panel-body">
      <div class="section"><div class="section-title">外观</div>
        <div class="settings-row"><div class="info"><div class="t">主题</div><div class="d">跟随系统或固定浅色 / 深色。</div></div><div class="segmented"><button class="${state.theme === 'light' ? 'on' : ''}" data-action="theme-set" data-theme="light">${icon('sun')}浅色</button><button class="${state.theme === 'dark' ? 'on' : ''}" data-action="theme-set" data-theme="dark">${icon('moon')}深色</button><button data-action="toast" data-msg="跟随系统（原型未模拟系统切换）">跟随系统</button></div></div>
        <div class="settings-row"><div class="info"><div class="t">语言</div><div class="d">界面语言；切换后整个应用与桌宠保持一致（原型仅演示中文）。</div></div><select class="select" style="width:130px"><option>中文</option><option>English</option></select></div>
      </div>
      <div class="section"><div class="section-title">启动与更新</div>
        ${tgl('autoLaunch', '开机自启动 MuxLayer', '登录系统时自动打开应用。')}
        ${tgl('checkUpdateOnStart', '启动时检查更新', '静默检查，有更新时只在侧栏显示标记，不弹出打断卡片。')}
        ${tgl('autoUpdate', '自动下载更新', '发现新版本后自动下载并在下次启动安装。')}
      </div>
      <div class="section"><div class="section-title">网关与界面</div>
        <div class="callout">${icon('info')}<div style="flex:1"><div class="title">网关配置已统一到「网关」页</div><div class="body">端口、协议、自动启动、日志保留、成本预算、自动压缩、保持唤醒与代理都在网关页维护，这里不再重复。</div></div><button class="btn btn-sm" data-action="goto" data-page="gateway">打开网关</button></div>
        <div class="settings-row" style="margin-top:8px"><div class="info"><div class="t">快速配置向导</div><div class="d">重新运行首次配置流程（供应商 → 客户端 → 验证）。</div></div><button class="btn btn-sm" data-action="goto" data-page="quick-setup">重新打开</button></div>
        <div class="settings-row"><div class="info"><div class="t">侧边栏折叠</div><div class="d">在 1024px 以下窗口自动收起为图标栏。</div></div><button class="btn btn-sm" data-action="toast" data-msg="折叠状态已切换（原型演示）">切换</button></div>
      </div>
    </div></div>`;
  } else if (tab === 'security') {
    body = `<div class="panel"><div class="panel-body">
      <div class="section"><div class="section-title">本机访问令牌</div>
        <div class="kv">
          <dt>认证模式</dt><dd>本地令牌文件 <span class="hint">（local_token_file）</span></dd>
          <dt>令牌路径</dt><dd class="mono" style="word-break:break-all">~/Library/Application Support/com.mengmian.agentgate/token</dd>
          <dt>当前令牌</dt><dd class="mono">ag_local_••••••••••••cdef</dd>
          <dt>Codex 认证</dt><dd>key_swap（写入时替换 <span class="mono">OPENAI_API_KEY</span>）</dd>
          <dt>Claude Code 认证</dt><dd>inline_token</dd>
        </div>
        <div class="row" style="margin-top:12px"><button class="btn btn-primary" data-action="copy" data-copy="ag_local_demo_token">${icon('copy')}复制令牌</button><button class="btn btn-danger" data-action="confirm-token-regen">${icon('refresh')}重新生成令牌</button><button class="btn" data-action="toast" data-msg="已打开令牌文件夹（原型演示）">${icon('folder')}打开令牌文件夹</button></div>
        <p class="hint" style="margin:10px 0 0">令牌只保存在本机数据目录；重新生成后，需要重新应用客户端配置或重启使用该令牌的客户端。</p>
      </div>
    </div></div>`;
  } else if (tab === 'data') {
    body = `<div class="panel"><div class="panel-body">
      <div class="section"><div class="section-title">配置导入导出</div>
        <p class="hint" style="margin:0 0 8px">导出供应商与路由配置为 JSON，便于迁移或备份。导入会替换当前供应商与路由；请求日志、定价等历史数据不受影响。</p>
        <label class="row" style="gap:6px;font-size:12px;color:var(--text-2)"><input type="checkbox" />导出时包含 API Key（仅用于本机迁移，请勿分享）</label>
        <div class="row wrap" style="margin-top:8px"><button class="btn" data-action="toast" data-msg="已导出 agentgate-config-20261215.json（原型演示）">${icon('download')}导出配置</button><button class="btn" data-action="toast" data-msg="分享码已复制，不含密钥（原型演示）">${icon('copy')}复制分享码</button><button class="btn" data-action="toast" data-msg="请选择配置文件（原型演示）">${icon('upload')}导入文件</button></div>
      </div>
      <div class="section"><div class="section-title">模型价格（${state.pricing.length}）</div>
        <div class="table-wrap"><table class="table">
          <thead><tr><th>供应商</th><th>模型</th><th class="num">输入 $/1M</th><th class="num">输出 $/1M</th><th>来源</th><th></th></tr></thead>
          <tbody>${state.pricing.map((r) => `<tr>
            <td>${esc(r.provider)}</td><td class="mono">${esc(r.model)}</td>
            <td class="num"><input class="input mono" style="width:86px;text-align:right" value="${r.input.toFixed(2)}" /></td>
            <td class="num"><input class="input mono" style="width:86px;text-align:right" value="${r.output.toFixed(2)}" /></td>
            <td>${r.custom ? skillTag('自定义', 'accent') : skillTag('默认')}</td>
            <td class="num">${r.custom ? `<button class="btn btn-sm btn-ghost btn-icon" title="删除" aria-label="删除价格" data-action="pricing-delete" data-id="${r.id}">${icon('trash')}</button>` : ''}</td>
          </tr>`).join('')}</tbody>
        </table></div>
        <p class="hint" style="margin:8px 0 0">价格用于日志与用量页的费用计算；未定价模型显示“未定价”，不参与成本汇总。修改后失焦或保存即生效。</p>
      </div>
    </div></div>`;
  } else if (tab === 'pet') {
    const pets = [['robot', '🤖', '网关机器人'], ['pixel-cat', '🐱', '像素猫'], ['slime', '🟣', '史莱姆'], ['ghost', '👻', '幽灵'], ['fox', '🦊', '狐狸'], ['octopus', '🐙', '章鱼']];
    body = `<div class="panel"><div class="panel-body">
      <div class="section"><div class="section-title">桌面宠物</div>
        <div class="callout">${icon('info')}<div><div class="title">默认关闭，需手动开启</div><div class="body">桌宠是可选功能。开启后才会显示悬浮窗；主动搭话会调用模型并消耗额度，默认关闭该行为。</div></div></div>
        ${tgl('petVisible', '显示桌面宠物', '在桌面显示悬浮宠物窗口。')}
        ${tgl('petProactive', '允许主动搭话', '会按间隔调用当前模型的 API，产生 token 费用。')}
        ${tgl('petClickThrough', '鼠标穿透', '开启后点击会穿过宠物窗口；请从托盘或本页关闭。')}
      </div>
      <div class="section"><div class="section-title">宠物类型</div>
        <div class="pet-grid">${pets.map(([id, e, name]) => `<button class="pet-card ${state.settings.petType === id ? 'on' : ''}" style="border-color:var(--border)" data-action="pet-select" data-id="${id}"><div class="pet-emoji">${e}</div><div style="font-size:12px;font-weight:500;margin-top:4px">${name}</div>${state.settings.petType === id ? `<div class="hint" style="color:var(--accent)">当前</div>` : ''}</button>`).join('')}</div>
      </div>
      <div class="section"><div class="section-title">宠物聊天</div>
        <div class="row"><span class="hint">聊天记录与桌宠共享；聊天页面已从主导航移到此处。</span><button class="btn btn-sm" data-action="toast" data-msg="打开宠物聊天（原型演示）">打开宠物聊天</button></div>
      </div>
    </div></div>`;
  } else {
    body = `<div class="panel"><div class="panel-body">
      <div class="section"><div class="row" style="gap:12px"><div class="logo-mark" style="width:36px;height:36px;border-radius:8px;font-size:15px">M</div><div><div class="strong" style="font-size:15px">MuxLayer</div><div class="hint">版本 2.0.13 · MIT License · 本地 AI 模型与 Agent 控制工具</div></div><div class="spacer"></div><button class="btn" data-action="toast" data-msg="已是最新版本（原型演示）">${icon('refresh')}检查更新</button></div></div>
      <div class="section">${tgl('autoUpdate', '自动检查并下载更新', '有新版本时在后台下载，下次启动安装；不再每次启动弹出卡片。')}</div>
      <div class="section"><div class="row wrap" style="gap:8px"><button class="btn" data-action="toast" data-msg="打开文档（原型演示）">${icon('book')}使用文档</button><button class="btn" data-action="toast" data-msg="打开问题反馈（原型演示）">${icon('external')}问题反馈</button><button class="btn" data-action="toast" data-msg="诊断包已生成（原型演示）">${icon('download')}导出诊断包</button></div></div>
      <div class="section"><div class="hint">构建：2.0.13 (arm64) · Tauri 2 · 本地数据目录 ~/Library/Application Support/com.mengmian.agentgate</div></div>
    </div></div>`;
  }
  return pageHead('设置', '外观、安全、数据、宠物与关于。') + tabs + body;
}

function pageQuickSetup() {
  const step = state.quickStep;
  const steps = `<div class="quick-steps">
    <div class="quick-step ${step === 1 ? 'on' : step > 1 ? 'done' : ''}"><span class="n">${step > 1 ? '✓' : '1'}</span>API Key</div><span class="quick-line"></span>
    <div class="quick-step ${step === 2 ? 'on' : step > 2 ? 'done' : ''}"><span class="n">${step > 2 ? '✓' : '2'}</span>选择客户端</div><span class="quick-line"></span>
    <div class="quick-step ${step === 3 ? 'on' : ''}"><span class="n">3</span>启动并验证</div>
  </div>`;
  if (step === 1) {
    return pageHead('快速配置', '三步完成首次配置。可以随时退出，稍后在设置中重新打开。') + steps + `
      <div class="panel narrow" style="max-width:640px;margin:0 auto"><div class="panel-body">
        <div class="section-title" style="font-size:14px">粘贴 API Key</div>
        <p class="hint" style="margin:0 0 10px">支持 sk- / tp- / deepseek- / sk-ant- 等常见前缀，自动识别供应商。</p>
        <div class="field"><label for="qs-key">API Key</label><input class="input mono" id="qs-key" placeholder="粘贴 API Key，或手动选择供应商" value="sk-demo-xxxxxxxx" /><span class="desc">原型演示：不会保存任何密钥。</span></div>
        <div class="form-grid" style="margin-top:10px">
          <div class="field"><label for="qs-provider">供应商</label><select class="select" id="qs-provider"><option>DeepSeek</option><option>OpenAI</option><option>Anthropic</option><option>Kimi</option><option>自定义 OpenAI 兼容</option></select></div>
          <div class="field"><label for="qs-model">默认模型</label><input class="input" id="qs-model" value="deepseek-chat" /></div>
        </div>
        ${state.quickErr ? `<p class="error-text" style="margin:8px 0 0">请输入 API Key 并选择供应商后再继续。</p>` : ''}
        <div class="row" style="justify-content:flex-end;margin-top:14px"><button class="btn" data-action="goto" data-page="overview">取消</button><button class="btn btn-primary" data-action="quick-next">下一步 ${icon('arrowRight')}</button></div>
      </div></div>`;
  }
  if (step === 2) {
    const detected = ['codex', 'claude_code', 'opencode'];
    const clients = state.clients.map((c) => {
      const det = detected.includes(c.id);
      return `<label class="row" style="padding:8px 10px;border:1px solid var(--border);border-radius:6px;justify-content:space-between;cursor:pointer">
        <span class="row" style="gap:8px"><div class="client-avatar">${esc(c.mark)}</div><span><span style="font-size:13px">${esc(c.name)}</span><span class="hint"> · ${det ? '检测到配置' : '未检测到'}</span></span></span>
        <input type="checkbox" data-quick-client="${c.id}" ${state.quickClients[c.id] ? 'checked' : ''} ${det ? '' : 'disabled'} aria-label="${esc(c.name)}" />
      </label>`;
    }).join('');
    return pageHead('快速配置', '选择要接入的客户端。只勾选你实际使用的客户端。') + steps + `
      <div class="panel" style="max-width:760px;margin:0 auto"><div class="panel-body">
        <div class="row" style="margin-bottom:10px"><div><div class="section-title" style="margin:0;font-size:14px">选择客户端</div><div class="hint">检测到 ${detected.length} / 10 个客户端；未检测到的客户端默认不可选。</div></div><div class="spacer"></div><button class="btn btn-sm" data-action="toast" data-msg="重新检测完成（原型演示）">${icon('refresh')}重新检测</button></div>
        <div style="display:grid;grid-template-columns:1fr 1fr;gap:8px">${clients}</div>
        <div class="row" style="justify-content:space-between;margin-top:14px"><button class="btn" data-action="quick-back">${icon('arrowLeft')}上一步</button><button class="btn btn-primary" data-action="quick-start">${icon('zap')}开始配置</button></div>
      </div></div>`;
  }
  return pageHead('快速配置', '配置完成。') + steps + `
    <div class="panel" style="max-width:760px;margin:0 auto"><div class="panel-body">
      <div class="row" style="gap:10px"><span class="dot ok" style="width:9px;height:9px"></span><div><div class="strong" style="font-size:14px">已完成配置</div><div class="hint">供应商已创建 · 网关已启动 · 已应用 2 个客户端配置 · 真实探测通过</div></div></div>
      <div class="section" style="margin-top:12px"><div class="section-title">发送第一条请求</div>
        <pre class="code">curl http://127.0.0.1:9090/v1/chat/completions \\
  -H "Authorization: Bearer $MUXLAYER_TOKEN" \\
  -H "Content-Type: application/json" \\
  -d '{"model":"deepseek-chat","messages":[{"role":"user","content":"ping"}]}'</pre>
        <div class="row" style="margin-top:10px"><button class="btn" data-action="copy" data-copy="curl http://127.0.0.1:9090/v1/chat/completions -H 'Authorization: Bearer \$MUXLAYER_TOKEN' -d '{\"model\":\"deepseek-chat\",\"messages\":[{\"role\":\"user\",\"content\":\"ping\"}]}'">${icon('copy')}复制命令</button><div class="spacer"></div><button class="btn" data-action="goto" data-page="clients">查看客户端</button><button class="btn btn-primary" data-action="goto" data-page="overview">返回概览</button></div>
      </div>
    </div></div>`;
}

/* ── Page dispatch ── */
const PAGES = {
  overview: pageOverview,
  providers: pageProviders,
  routes: pageRoutes,
  gateway: pageGateway,
  logs: pageLogs,
  sessions: pageSessions,
  clients: pageClients,
  'agent-gateway': pageAgentGateway,
  extensions: pageExtensions,
  diagnostics: pageDiagnostics,
  settings: pageSettings,
  'quick-setup': pageQuickSetup,
};

function renderShell() {
  const running = gatewayRunning();
  const meta = PAGE_META[state.page] || PAGE_META.overview;
  const nav = NAV.map((g) => `
    <div class="nav-section">
      ${g.section ? `<div class="nav-label">${g.section}</div>` : ''}
      ${g.items.map((it) => `<button class="nav-item ${state.page === it.id ? 'active' : ''}" data-action="goto" data-page="${it.id}" title="${it.label}" ${state.page === it.id ? 'aria-current="page"' : ''}>
        <span class="ico">${icon(it.icon, '', 16)}</span><span class="txt">${it.label}</span>
        ${it.id === 'gateway' && running ? '<span class="live-dot" title="网关运行中"></span>' : ''}
        ${it.id === 'providers' ? `<span class="count">${state.providers.length}</span>` : ''}
        ${it.id === 'sessions' && state.mode === 'running' ? '<span class="live-dot"></span>' : ''}
      </button>`).join('')}
    </div>`).join('');
  let content;
  try { content = PAGES[state.page](); } catch (err) { content = errorPanel('页面渲染失败', String(err)); }
  return `
    <aside class="sidebar">
      <div class="sidebar-head">
        <div class="logo-mark">M</div><span class="name">MuxLayer</span>
        <button class="btn btn-ghost btn-icon btn-sm collapse-btn" title="折叠侧边栏" aria-label="折叠侧边栏" data-action="toast" data-msg="侧边栏折叠（原型演示）">${icon('layers')}</button>
      </div>
      <nav class="nav" aria-label="主导航">${nav}</nav>
      <div class="sidebar-foot"><span class="dot ${running ? 'ok' : ''}"></span><span class="brand-text">${running ? '网关运行中' : '网关未启动'}</span><span class="ver">v2.0.13</span></div>
    </aside>
    <div class="app-main">
      <header class="topbar">
        <div class="crumbs"><span class="page">${esc(meta.title)}</span></div>
        <div class="grow"></div>
        <button class="gateway-chip ${running ? 'running' : ''}" data-action="goto" data-page="gateway" title="打开网关页面">
          <span class="dot ${running ? 'ok pulse' : ''}"></span><span>${running ? '网关运行中' : '网关未启动'}</span>${running ? '<span class="addr">127.0.0.1:9090</span>' : ''}
        </button>
        <button class="cmdk-btn" data-action="open-cmdk" aria-label="打开命令面板">${icon('search')}<kbd>⌘K</kbd></button>
      </header>
      <main class="content"><div class="page" id="page-root">${content}</div></main>
    </div>`;
}

/* ── Overlays ── */
function renderOverlay() {
  const root = $('#overlay-root');
  const m = state.modal;
  if (!m) { root.innerHTML = ''; return; }
  let html = '';
  if (m.type === 'provider-detail') {
    const p = state.providers.find((x) => x.id === m.id);
    if (!p) { root.innerHTML = ''; return; }
    const healthCls = p.health === 'ok' ? 'ok' : 'warn';
    html = `<div class="overlay drawer-overlay" data-action="overlay-close"><aside class="drawer" role="dialog" aria-modal="true" aria-label="${esc(p.name)} 详情">
      <div class="drawer-head"><div class="provider-avatar">${esc(p.mark)}</div><div><h2>${esc(p.name)} ${p.active ? '<span class="tag accent">当前供应商</span>' : ''}</h2><div class="hint mono">${esc(p.url)}</div></div><div class="spacer"></div><button class="btn btn-ghost btn-icon" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="drawer-body">
        <div class="row wrap" style="gap:14px;padding-bottom:12px;border-bottom:1px solid var(--border)">
          <div><div class="hint">健康</div><div class="status ${healthCls}">${statusDot(healthCls)}${esc(p.healthText)}</div></div>
          <div><div class="hint">24h 成功率</div><div class="strong">${esc(p.success)}</div></div>
          <div><div class="hint">平均延迟</div><div class="strong">${esc(p.latency)}</div></div>
          <div><div class="hint">24h 请求</div><div class="strong">${esc(p.req24)}</div></div>
          <div><div class="hint">7 天费用</div><div class="strong">${esc(p.cost7)}</div></div>
        </div>
        <div class="row wrap" style="margin:12px 0">
          <button class="btn btn-primary" data-action="provider-test" data-id="${p.id}" ${state.providerTest === 'running' ? 'disabled' : ''}>${icon(state.providerTest === 'running' ? 'spinner' : 'pulse', state.providerTest === 'running' ? 'spin' : '')}${state.providerTest === 'running' ? '测试中…' : '测试连接'}</button>
          <button class="btn" data-action="toast" data-msg="打开编辑表单（原型演示）">${icon('edit')}编辑</button>
          ${!p.active ? `<button class="btn" data-action="provider-set-active" data-id="${p.id}">${icon('star')}设为当前</button>` : ''}
          <div class="spacer"></div>
          <button class="btn btn-danger" data-action="provider-delete" data-id="${p.id}">${icon('trash')}删除</button>
        </div>
        ${state.providerTest === 'running' ? `<div class="callout">${icon('spinner', 'spin')}<div><div class="title">正在测试连接并探测模型能力…</div><div class="body">会发送一次最小请求；结果不会修改你的默认模型。</div></div></div>` : ''}
        ${state.providerTest === 'ok' ? `<div class="callout" style="border-color:var(--accent-border);background:var(--success-soft)">${icon('check')}<div><div class="title">连接正常 · 1.2s</div><div class="body">鉴权通过 · 返回 3 个可用模型 · 能力矩阵已更新（未覆盖默认模型）。</div></div></div>` : ''}
        ${state.providerTest === 'err' ? `<div class="callout err">${icon('alert')}<div><div class="title">连接失败 · HTTP 401</div><div class="body">${esc(p.lastError || 'api key invalid')} · 建议在编辑页更新 API Key 后重试。</div></div></div>` : ''}
        <div class="detail-block" style="margin-top:12px"><h3>配置</h3>
          <dl class="kv">
            <dt>默认模型</dt><dd class="mono">${esc(p.model)}</dd>
            <dt>API 密钥</dt><dd class="mono">${esc(p.key)}</dd>
            <dt>协议</dt><dd>${p.protocols.map((x) => skillTag(x, 'outline')).join(' ')}</dd>
            <dt>超时</dt><dd>${p.timeout}s</dd>
            <dt>最近错误</dt><dd>${p.lastError ? `<span style="color:var(--warning)">${esc(p.lastError)}</span>` : '<span class="hint">无</span>'}</dd>
          </dl>
        </div>
        <div class="detail-block"><h3>延迟趋势（近 7 天）</h3>
          <div class="bars" style="height:70px">${[46, 33, 58, 42, 70, 54, 62].map((v) => `<div class="bar-col"><div class="bar" style="height:${v}%;${p.health === 'warn' ? 'background:var(--warning)' : ''}"></div><span class="day">${['9', '10', '11', '12', '13', '14', '15'][[46, 33, 58, 42, 70, 54, 62].indexOf(v)] || ''}</span></div>`).join('')}</div>
          <div class="hint">平均 ${esc(p.latency)} · P95 ${esc(p.p95)}</div>
        </div>
      </div>
    </aside></div>`;
  } else if (m.type === 'provider-add') {
    const quick = state.providerModal === 'quick';
    html = `<div class="overlay" data-action="overlay-close"><div class="modal" role="dialog" aria-modal="true" aria-label="添加供应商">
      <div class="modal-head"><h2>添加供应商</h2><button class="btn btn-ghost btn-icon x" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="modal-body">
        ${quick ? `
          <div class="field"><label for="pa-key">粘贴 API Key 自动识别供应商</label><input class="input mono" id="pa-key" placeholder="sk-xxx / tp-xxx / deepseek-xxx / sk-ant-xxx …" autofocus /><span class="desc">密钥只保存在本机；识别失败时可手动设置。</span></div>
          <div class="field" style="margin-top:10px"><label for="pa-type">供应商类型</label><select class="select" id="pa-type"><option>DeepSeek</option><option>OpenAI</option><option>Anthropic</option><option>Kimi</option><option>自定义 OpenAI 兼容</option></select></div>
          <div class="row" style="margin-top:12px"><button class="btn btn-ghost" data-action="provider-modal-mode" data-mode="manual">手动设置 ${icon('arrowRight')}</button></div>
        ` : `
          <div class="form-grid">
            <div class="field"><label for="pm-type">类型</label><select class="select" id="pm-type"><option>DeepSeek</option><option>OpenAI</option><option>Anthropic</option><option>Kimi</option><option>自定义 OpenAI 兼容</option></select></div>
            <div class="field"><label for="pm-name">名称</label><input class="input" id="pm-name" placeholder="例如：DeepSeek" /></div>
            <div class="field span2"><label for="pm-url">Base URL</label><input class="input mono" id="pm-url" placeholder="https://api.deepseek.com" /></div>
            <div class="field span2"><label for="pm-key">API Key</label><input class="input mono" id="pm-key" placeholder="sk-…" /></div>
            <div class="field"><label for="pm-model">默认模型</label><input class="input mono" id="pm-model" placeholder="deepseek-chat" /></div>
            <div class="field"><label for="pm-reason">推理模型（可选）</label><input class="input mono" id="pm-reason" placeholder="deepseek-reasoner" /></div>
          </div>
          <p class="hint" style="margin:10px 0 0">模型列表与能力矩阵可在保存后通过“拉取模型”补充；高级协议端点、超时、模型映射在编辑页展开。</p>
          <div class="row" style="margin-top:10px"><button class="btn btn-ghost" data-action="provider-modal-mode" data-mode="quick">${icon('arrowLeft')}粘贴 Key 快速创建</button></div>
        `}
      </div>
      <div class="modal-foot">
        ${quick ? `<span class="hint" style="margin-right:auto">按 Enter 快速创建</span>` : `<span class="hint" style="margin-right:auto">必填项：名称、Base URL、默认模型</span>`}
        <button class="btn" data-action="close-modal">取消</button>
        <button class="btn btn-primary" data-action="provider-submit" data-mode="${state.providerModal}">${quick ? '创建供应商' : '创建供应商'}</button>
      </div>
    </div></div>`;
  } else if (m.type === 'log-detail') {
    const l = state.logs.find((x) => x.id === m.id);
    if (!l) { root.innerHTML = ''; return; }
    const ok = l.status < 400;
    const isErr = !ok;
    const raw = state.logDrawerTab === 'request' ? l.input : l.output || '(无响应体)';
    const conv = state.logDrawerTab === 'request' ? l.converted : l.output || '(空)';
    const shown = state.logDrawerMode === 'raw' ? raw : conv;
    html = `<div class="overlay drawer-overlay" data-action="overlay-close"><aside class="drawer" role="dialog" aria-modal="true" aria-label="请求详情">
      <div class="drawer-head"><h2>请求详情</h2><span class="log-status ${ok ? 'ok' : 'err'}">${l.status}</span><span class="hint mono">${esc(l.id)}</span><div class="spacer"></div><button class="btn btn-ghost btn-icon" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="drawer-body">
        <div class="row wrap" style="gap:12px 22px;padding-bottom:12px;border-bottom:1px solid var(--border)">
          <div><div class="hint">时间</div><div class="mono">${esc(l.time)}</div></div>
          <div><div class="hint">客户端</div><div>${esc(l.client)}</div></div>
          <div><div class="hint">供应商 / 模型</div><div>${esc(l.provider)} · <span class="mono">${esc(l.model)}</span></div></div>
          <div><div class="hint">路由配置</div><div>${esc(l.profile)}</div></div>
          <div><div class="hint">延迟</div><div class="mono">${esc(l.latency)}</div></div>
          <div><div class="hint">Tokens</div><div class="mono">${esc(l.din)} 入 / ${esc(l.dout)} 出</div></div>
          <div><div class="hint">成本</div><div class="mono">${esc(l.cost)}</div></div>
          <div><div class="hint">来源</div><div>${esc(l.source)}</div></div>
        </div>
        ${isErr && l.error ? `<div class="callout err" style="margin-top:12px">${icon('alert')}<div><div class="title">${esc(l.error.code)} · ${esc(l.error.message)}</div><div class="body">${esc(l.error.hint || '')}</div><div class="hint" style="margin-top:4px">供应商：${esc(l.error.provider || l.provider)} · 路由处理：${esc(l.error.fallback || '无')}</div></div></div>` : ''}
        <div class="detail-block" style="margin-top:12px">
          <div class="row" style="margin-bottom:8px">
            <div class="segmented"><button class="${state.logDrawerTab === 'request' ? 'on' : ''}" data-action="log-drawer-tab" data-tab="request">请求体</button><button class="${state.logDrawerTab === 'response' ? 'on' : ''}" data-action="log-drawer-tab" data-tab="response">响应体</button></div>
            <div class="segmented" style="margin-left:auto"><button class="${state.logDrawerMode === 'raw' ? 'on' : ''}" data-action="log-drawer-mode" data-mode="raw">原始</button><button class="${state.logDrawerMode === 'converted' ? 'on' : ''}" data-action="log-drawer-mode" data-mode="converted">转换后</button></div>
            <button class="btn btn-sm btn-ghost" data-action="copy" data-copy="${esc(shown)}">${icon('copy')}复制</button>
          </div>
          <pre class="code ${state.logCodeOpen ? 'expanded' : ''}" style="${state.logCodeOpen ? '' : 'max-height:150px'}">${esc(shown)}</pre>
          <div class="row" style="margin-top:6px"><button class="btn btn-sm btn-ghost" data-action="toggle-log-code">${state.logCodeOpen ? '收起' : '展开全部'}</button><div class="spacer"></div><button class="btn btn-sm" data-action="log-export">${icon('download')}导出复现包</button></div>
        </div>
        <details style="margin-top:12px;font-size:12px"><summary class="hint" style="cursor:pointer">路由决策与 trace</summary><pre class="code" style="margin-top:8px">{"trace_id":"${esc(l.id)}","route_profile":"${esc(l.profile)}","attempts":[{"provider":"${esc(l.provider)}","model":"${esc(l.model)}","status":${l.status}}],"degradations":[]}</pre></details>
      </div>
    </aside></div>`;
  } else if (m.type === 'confirm') {
    html = `<div class="overlay" data-action="overlay-close"><div class="modal" style="width:420px" role="alertdialog" aria-modal="true" aria-label="${esc(m.title)}">
      <div class="modal-head"><h2>${esc(m.title)}</h2><button class="btn btn-ghost btn-icon x" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="modal-body"><p style="margin:0;color:var(--text-2);font-size:12px">${esc(m.message)}</p></div>
      <div class="modal-foot"><button class="btn" data-action="close-modal">取消</button><button class="btn ${m.danger ? 'btn-danger-solid' : 'btn-primary'}" data-action="confirm-run">${esc(m.confirmLabel || '确认')}</button></div>
    </div></div>`;
  } else if (m.type === 'route-template') {
    html = `<div class="overlay" data-action="overlay-close"><div class="modal" role="dialog" aria-modal="true" aria-label="场景模板">
      <div class="modal-head"><h2>场景模板</h2><button class="btn btn-ghost btn-icon x" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="modal-body">
        <div class="field"><label for="rt-tpl">模板</label><select class="select" id="rt-tpl"><option>任务拆分：主对话 + 思考 + 后台子任务</option><option>本地优先：本地模型处理简单任务</option></select></div>
        <div class="form-grid" style="margin-top:12px">
          <div class="field"><label>主对话供应商</label><select class="select"><option>DeepSeek</option><option>OpenAI Work</option></select></div>
          <div class="field"><label>思考供应商</label><select class="select"><option>与主对话相同</option><option>DeepSeek</option></select></div>
          <div class="field"><label>后台 / 子任务</label><select class="select"><option>无</option><option>Kimi Coding</option></select></div>
          <div class="field"><label>候选排序</label><select class="select"><option>列表顺序</option><option>优先最便宜</option></select></div>
        </div>
        <div class="panel" style="margin-top:12px;background:var(--surface-2)"><div class="panel-body" style="padding:10px 12px">
          <div class="strong" style="font-size:12px">将应用到以下路由配置</div>
          <div class="row wrap" style="gap:6px;margin-top:6px">${state.routes.map((r) => skillTag(r.name, 'outline')).join('')}</div>
          <label class="row" style="margin-top:10px;gap:6px;font-size:12px"><input type="checkbox" />同时写入其他默认路由（Codex / Claude Code / Chat）</label>
          <div class="hint" style="margin-top:6px">未勾选时只修改当前路由。勾选后会列出每个受影响的路由名称与变更。</div>
        </div></div>
      </div>
      <div class="modal-foot"><button class="btn" data-action="close-modal">取消</button><button class="btn btn-primary" data-action="route-template-apply">套用模板</button></div>
    </div></div>`;
  } else if (m.type === 'route-create') {
    html = `<div class="overlay" data-action="overlay-close"><div class="modal" style="width:460px" role="dialog" aria-modal="true" aria-label="创建路由配置">
      <div class="modal-head"><h2>创建路由配置</h2><button class="btn btn-ghost btn-icon x" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="modal-body">
        <div class="field"><label for="rc-name">配置名称</label><input class="input" id="rc-name" placeholder="例如：Cursor Default" /><span class="error-text" id="rc-err" style="display:none">请输入配置名称</span></div>
        <div class="field" style="margin-top:10px"><label for="rc-proto">客户端入口 / 输入协议</label><select class="select" id="rc-proto"><option>OpenAI Responses</option><option>Anthropic Messages</option><option>OpenAI Chat Completions</option></select></div>
      </div>
      <div class="modal-foot"><button class="btn" data-action="close-modal">取消</button><button class="btn btn-primary" data-action="route-create-submit">保存</button></div>
    </div></div>`;
  } else if (m.type === 'conditions') {
    html = `<div class="overlay" data-action="overlay-close"><div class="modal" style="width:500px" role="dialog" aria-modal="true" aria-label="路由条件">
      <div class="modal-head"><h2>路由条件</h2><button class="btn btn-ghost btn-icon x" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="modal-body">
        <p class="hint" style="margin:0 0 10px">仅在请求满足以下全部条件时，才会选择这个供应商。</p>
        <div class="form-grid">
          <div class="field span2"><label>预设</label><div class="row wrap" style="gap:10px;font-size:12px"><label><input type="checkbox" id="cond-images" /> 包含图片</label><label><input type="checkbox" id="cond-tools" /> 包含工具调用</label><label><input type="checkbox" id="cond-long" /> 长文本（≥100k 字符）</label></div></div>
          <div class="field span2"><label for="cond-model">模型覆盖（可选）</label><input class="input mono" id="cond-model" placeholder="例如：claude-opus-4-5" /></div>
        </div>
      </div>
      <div class="modal-foot"><button class="btn btn-danger" data-action="route-condition-clear" style="margin-right:auto">清除所有</button><button class="btn" data-action="close-modal">取消</button><button class="btn btn-primary" data-action="route-condition-save">保存条件</button></div>
    </div></div>`;
  } else if (m.type === 'client-apply') {
    const c = state.clients.find((x) => x.id === m.id) || state.clients[0];
    html = `<div class="overlay" data-action="overlay-close"><div class="modal" style="width:520px" role="dialog" aria-modal="true" aria-label="应用配置">
      <div class="modal-head"><h2>应用 MuxLayer 配置到 ${esc(c.name)}？</h2><button class="btn btn-ghost btn-icon x" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="modal-body"><p style="margin:0 0 8px;font-size:12px;color:var(--text-2)">将写入 <span class="mono">${esc(c.path)}</span>，并把原始认证信息备份到本地历史，可随时回滚。</p>
        <div class="callout">${icon('info')}<div class="body">供应商：DeepSeek · 模型：deepseek-chat · 网关地址：http://127.0.0.1:9090</div></div></div>
      <div class="modal-foot"><button class="btn" data-action="close-modal">取消</button><button class="btn btn-primary" data-action="client-apply-confirm" data-id="${c.id}">应用</button></div>
    </div></div>`;
  } else if (m.type === 'post-apply') {
    const c = state.clients.find((x) => x.id === m.id) || state.clients[0];
    html = `<div class="overlay" data-action="overlay-close"><div class="modal" style="width:520px" role="dialog" aria-modal="true" aria-label="配置已写入">
      <div class="modal-head"><h2>${icon('check')} 配置已写入</h2><button class="btn btn-ghost btn-icon x" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="modal-body">
        <p style="margin:0 0 10px;font-size:12px;color:var(--text-2)"><strong>${esc(c.name)}</strong> 已切换到 MuxLayer。${m.needRestart ? '检测到客户端进程正在运行，重启后新配置才会生效。' : '当前未检测到运行中的进程，下次启动客户端即可生效。'}</p>
        ${m.needRestart ? `<div class="callout warn">${icon('alert')}<div style="flex:1"><div class="title">客户端进程正在运行</div><div class="body">结束进程后重新打开客户端，新的网关配置才会生效。</div></div><button class="btn btn-sm" data-action="toast" data-msg="已结束客户端进程（原型演示）">结束进程</button></div>` : ''}
        <div class="detail-block" style="margin-top:12px"><dl class="kv"><dt>配置文件</dt><dd class="mono">${esc(c.path)}</dd><dt>备份快照</dt><dd>已创建 · 可在「历史」中回滚</dd></dl></div>
      </div>
      <div class="modal-foot"><button class="btn btn-primary" data-action="close-modal">完成</button></div>
    </div></div>`;
  } else if (m.type === 'mcp-add') {
    html = `<div class="overlay" data-action="overlay-close"><div class="modal" role="dialog" aria-modal="true" aria-label="添加 MCP server">
      <div class="modal-head"><h2>添加 MCP server</h2><button class="btn btn-ghost btn-icon x" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="modal-body">
        <div class="form-grid">
          <div class="field"><label for="mc-client">写入客户端</label><select class="select" id="mc-client"><option>Codex</option><option>Claude Code</option><option>OpenCode</option><option>Gemini CLI</option></select></div>
          <div class="field"><label for="mc-name">名称</label><input class="input" id="mc-name" placeholder="例如：github" /><span class="error-text" id="mc-err-name" style="display:none">名称必填</span></div>
          <div class="field span2"><label for="mc-cmd">命令</label><input class="input mono" id="mc-cmd" placeholder="npx -y @modelcontextprotocol/server-github" /><span class="error-text" id="mc-err-cmd" style="display:none">命令必填</span></div>
          <div class="field span2"><label for="mc-args">参数（一行一个）</label><textarea class="textarea mono" id="mc-args" rows="2"></textarea></div>
          <div class="field span2"><label for="mc-env">环境变量（KEY=value，一行一个）</label><textarea class="textarea mono" id="mc-env" rows="2" placeholder="GITHUB_TOKEN="></textarea></div>
        </div>
      </div>
      <div class="modal-foot"><button class="btn" data-action="close-modal">取消</button><button class="btn btn-primary" data-action="mcp-add-submit">保存</button></div>
    </div></div>`;
  } else if (m.type === 'session-new') {
    html = `<div class="overlay" data-action="overlay-close"><div class="modal" role="dialog" aria-modal="true" aria-label="新建会话">
      <div class="modal-head"><h2>新建 CodeLeveler 会话</h2><button class="btn btn-ghost btn-icon x" data-action="close-modal" aria-label="关闭">${icon('x')}</button></div>
      <div class="modal-body">
        <div class="field"><label for="sn-cwd">工作目录</label><input class="input mono" id="sn-cwd" value="/workspace/AgentGate" /></div>
        <div class="field" style="margin-top:10px"><label for="sn-mode">协作方式</label><select class="select" id="sn-mode"><option>对话（chat）</option><option>计划（plan）</option><option>目标（goal）</option></select></div>
        <div class="field" style="margin-top:10px"><label for="sn-input">初始指令</label><textarea class="textarea" id="sn-input" rows="3" placeholder="描述要完成的任务…"></textarea></div>
      </div>
      <div class="modal-foot"><button class="btn" data-action="close-modal">取消</button><button class="btn btn-primary" data-action="session-new-submit">创建</button></div>
    </div></div>`;
  } else if (m.type === 'cmdk') {
    html = `<div class="overlay" style="align-items:flex-start" data-action="overlay-close"><div class="cmdk" role="dialog" aria-modal="true" aria-label="命令面板">
      <input id="cmdk-input" data-input="cmdk" placeholder="搜索页面、供应商或操作…" autofocus />
      <div class="cmdk-list" id="cmdk-list">${cmdkItems('')}</div>
      <div class="row" style="padding:7px 12px;border-top:1px solid var(--border);font-size:11px;color:var(--text-3)"><span>↑↓ 选择</span><span>↵ 确认</span><span>Esc 关闭</span></div>
    </div></div>`;
  }
  root.innerHTML = html;
  const input = $('#cmdk-input');
  if (input) setTimeout(() => input.focus(), 0);
}

function cmdkItems(q) {
  const query = q.trim().toLowerCase();
  const pages = NAV.flatMap((g) => g.items).concat([{ id: 'quick-setup', label: '快速配置', icon: 'zap' }]);
  const pageMatches = pages.filter((p) => !query || p.label.toLowerCase().includes(query) || p.id.includes(query));
  const provMatches = state.providers.filter((p) => !query || p.name.toLowerCase().includes(query));
  let html = '';
  if (pageMatches.length) html += `<div class="cmdk-group">页面</div>` + pageMatches.map((p) => `<button class="cmdk-item" data-action="cmdk-goto" data-page="${p.id}">${icon(p.icon)}<span>${p.label}</span><span class="k">页面</span></button>`).join('');
  if (provMatches.length) html += `<div class="cmdk-group">供应商</div>` + provMatches.map((p) => `<button class="cmdk-item" data-action="cmdk-provider" data-id="${p.id}"><span class="provider-avatar" style="width:18px;height:18px;font-size:9px">${p.mark}</span><span>${esc(p.name)}</span><span class="k">查看详情</span></button>`).join('');
  if (!html) html = `<div class="state" style="padding:24px"><div class="title">没有匹配结果</div></div>`;
  return html;
}

/* ── Actions ── */
function setMode(mode) {
  state.mode = mode;
  if (mode === 'running') state.gatewayRunning = true;
  else if (mode === 'normal') state.gatewayRunning = false;
  render();
}
function goto(page, tab) {
  state.page = page;
  if (page === 'logs' && tab) state.logTab = tab;
  if (page === 'extensions' && tab) state.tabs.ext = tab;
  state.selectedProvider = state.selectedProvider;
  render();
}
function startGateway() {
  if (state.gatewayBusy) return;
  state.gatewayBusy = 'starting';
  render();
  setTimeout(() => {
    state.gatewayRunning = true;
    state.gatewayBusy = null;
    toast('网关已启动 · http://127.0.0.1:9090');
    render();
  }, 700);
}
function stopGateway() {
  state.gatewayRunning = false;
  state.gatewayBusy = null;
  state.mode = state.mode === 'running' ? 'normal' : state.mode;
  toast('网关已停止', 'warn');
  render();
}
function confirmThen(title, message, confirmLabel, action, payload = {}, danger = false) {
  state.modal = { type: 'confirm', title, message, confirmLabel, danger, action, payload };
  renderOverlay();
}
function runConfirmAction(m) {
  const { action, payload } = m;
  state.modal = null;
  if (action === 'provider-delete') {
    state.providers = state.providers.filter((p) => p.id !== payload.id);
    if (state.selectedProvider === payload.id) state.selectedProvider = state.providers[0]?.id;
    toast('供应商已删除');
  } else if (action === 'route-delete') {
    state.routes = state.routes.filter((r) => r.id !== payload.id);
    state.selectedRoute = state.routes[0]?.id || null;
    toast('路由配置已删除');
  } else if (action === 'route-remove') {
    const r = state.routes.find((x) => x.id === state.selectedRoute);
    if (r) {
      r.members = r.members.filter((x) => x.id !== payload.id);
      if (r.members.length && !r.members.some((x) => x.active)) { r.members[0].active = true; r.members[0].tag = '协议转换'; }
    }
    toast('已从路由移除');
  } else if (action === 'log-clear') {
    state.logs = [];
    toast('请求日志已清除');
  } else if (action === 'token-regen') {
    toast('令牌已重新生成；请重新应用客户端配置');
  } else if (action === 'mcp-delete') {
    state.mcpServers = state.mcpServers.filter((s) => s.id !== payload.id);
    toast('已从所选客户端删除 MCP server');
  } else if (action === 'skill-delete') {
    state.skills = state.skills.filter((s) => s.id !== payload.id);
    toast('技能已删除');
  } else if (action === 'pricing-delete') {
    state.pricing = state.pricing.filter((p) => p.id !== payload.id);
    toast('自定义价格已删除');
  } else if (action === 'client-apply') {
    state.clientApplied[payload.id] = true;
    state.modal = { type: 'post-apply', id: payload.id, needRestart: payload.id === 'codex' };
    renderOverlay();
    render();
    return;
  } else if (action === 'agw-config-mcp-confirm') {
    state.mcpConfigured = true;
    toast(`已写入 ${payload.id} 的 MCP 配置`);
  } else if (action === 'agw-stop-confirm') {
    toast('Agent 服务已停止', 'warn');
  } else if (action === 'agw-restart-confirm') {
    toast('Agent 服务已重启');
  } else if (action === 'mcp-sync-confirm') {
    toast('已同步到 Codex 与 Claude Code');
  }
  render();
  renderOverlay();
}

function handleAction(action, ds, el, event) {
  const route = () => state.routes.find((r) => r.id === state.selectedRoute);
  switch (action) {
    case 'overlay-close':
      if (event && event.target !== el) return;
      state.modal = null; state.providerTest = 'idle'; renderOverlay(); break;
    case 'close-modal':
      state.modal = null; state.providerTest = 'idle'; renderOverlay(); break;
    case 'reset-mode': setMode('normal'); break;
    case 'goto': goto(ds.page, ds.tab); break;
    case 'open-cmdk': state.modal = { type: 'cmdk' }; renderOverlay(); break;
    case 'cmdk-goto': state.modal = null; renderOverlay(); goto(ds.page); break;
    case 'cmdk-provider': state.modal = { type: 'provider-detail', id: ds.id }; state.providerTest = 'idle'; renderOverlay(); break;
    case 'gateway-start': startGateway(); break;
    case 'gateway-stop': stopGateway(); break;
    case 'gateway-restart':
      state.gatewayBusy = 'restarting'; render();
      setTimeout(() => { state.gatewayBusy = null; state.gatewayRunning = true; toast('网关已重启'); render(); }, 700);
      break;
    case 'gateway-save':
      state.gatewayBusy = 'saving'; render();
      setTimeout(() => { state.gatewayBusy = null; toast(state.gatewayRunning ? '配置已保存，重启网关后生效' : '配置已保存'); render(); }, 600);
      break;
    case 'focus-port': el?.closest('.page')?.querySelector('#gw-port')?.focus(); break;
    case 'copy':
      try { navigator.clipboard?.writeText(ds.copy || ''); } catch {}
      toast('已复制'); break;
    case 'toast': toast(ds.msg || '操作完成（原型演示）'); break;
    case 'clear-provider-search': state.providerSearch = ''; render(); break;
    case 'open-provider-add': state.modal = { type: 'provider-add' }; state.providerModal = 'quick'; renderOverlay(); break;
    case 'provider-modal-mode': state.providerModal = ds.mode; renderOverlay(); break;
    case 'provider-submit':
      if (ds.mode === 'manual') {
        const name = $('#pm-name')?.value.trim();
        const url = $('#pm-url')?.value.trim();
        const model = $('#pm-model')?.value.trim();
        if (!name || !url || !model) { toast('请填写名称、Base URL 与默认模型', 'warn'); return; }
        state.providers.push({ id: 'p' + Date.now(), name, mark: name.slice(0, 2).toUpperCase(), url, type: 'custom', model, active: false, key: 'sk-••••••••', protocols: ['Chat'], health: 'ok', healthText: '未测试', success: '—', latency: '—', p95: '—', req24: '0', cost7: '$0.00', lastError: null, timeout: 120 });
        toast(`已创建供应商「${name}」`);
      } else {
        const key = $('#pa-key')?.value.trim();
        if (!key) { toast('请粘贴 API Key', 'warn'); return; }
        toast('已识别供应商并创建（原型演示）');
      }
      state.modal = null; renderOverlay(); render(); break;
    case 'provider-open': state.selectedProvider = ds.id; state.modal = { type: 'provider-detail', id: ds.id }; state.providerTest = 'idle'; renderOverlay(); break;
    case 'provider-test': {
      state.providerTest = 'running';
      const pid = ds.id;
      if (state.modal?.type !== 'provider-detail') { state.modal = { type: 'provider-detail', id: pid }; }
      renderOverlay();
      setTimeout(() => {
        const p = state.providers.find((x) => x.id === pid);
        state.providerTest = p && p.health === 'warn' ? 'err' : 'ok';
        renderOverlay();
      }, 900);
      break;
    }
    case 'provider-set-active': {
      const p = state.providers.find((x) => x.id === ds.id);
      if (p) { state.providers.forEach((x) => { x.active = x.id === p.id; }); toast(`已将「${p.name}」设为当前供应商`); }
      render(); renderOverlay(); break;
    }
    case 'provider-edit': toast('打开供应商编辑表单（原型演示）'); break;
    case 'provider-delete': {
      const p = state.providers.find((x) => x.id === ds.id);
      if (p) confirmThen('删除供应商', `删除「${p.name}」？使用它的路由会变成不可用，此操作不可撤销。`, '删除', 'provider-delete', { id: p.id }, true);
      break;
    }
    case 'route-select': state.selectedRoute = ds.id; render(); break;
    case 'route-mode': {
      const r = route();
      state.routeModes[r.id] = ds.mode;
      toast(`已切换为${ds.mode === 'failover' ? '故障转移' : '固定'}模式`);
      render(); break;
    }
    case 'route-set-primary': {
      const r = route();
      r.members.forEach((m) => { m.active = m.id === ds.id; });
      toast('已切换主供应商'); render(); break;
    }
    case 'route-move': {
      const r = route();
      const idx = r.members.findIndex((m) => m.id === ds.id);
      const to = idx + Number(ds.dir);
      if (idx < 0 || to < 0 || to >= r.members.length) return;
      const [item] = r.members.splice(idx, 1);
      r.members.splice(to, 0, item);
      render(); break;
    }
    case 'route-remove': {
      const r = route();
      const m = r.members.find((x) => x.id === ds.id);
      if (m) confirmThen('从路由移除供应商', `将「${m.name}」从「${r.name}」移除？${m.active ? '它是当前主供应商，移除后会自动切换主供应商。' : ''}`, '移除', 'route-remove', { id: m.id }, true);
      break;
    }
    case 'route-add-provider': {
      const r = route();
      const p = state.providers.find((x) => x.id === state.routeAddSel);
      if (!p) return;
      r.members.push({ id: p.id, name: p.name, model: p.model, active: false, tag: p.protocols.length > 1 ? '原生代理' : '协议转换', cond: '无' });
      state.routeAddSel = '';
      toast(`已添加 ${p.name}`); render(); break;
    }
    case 'route-delete-open': {
      const r = route();
      confirmThen('删除路由配置', `删除「${r.name}」？该客户端入口将回退到默认路由配置。`, '删除', 'route-delete', { id: r.id }, true);
      break;
    }
    case 'route-set-default': { const r = route(); r.isDefault = true; toast('已设为默认配置'); render(); break; }
    case 'open-route-template': state.modal = { type: 'route-template' }; renderOverlay(); break;
    case 'route-template-apply': state.modal = null; renderOverlay(); toast('模板已应用到当前路由'); render(); break;
    case 'open-route-create': state.modal = { type: 'route-create' }; renderOverlay(); break;
    case 'route-create-submit': {
      const name = $('#rc-name')?.value.trim();
      if (!name) { const e = $('#rc-err'); if (e) e.style.display = 'block'; $('#rc-name')?.focus(); return; }
      const proto = $('#rc-proto')?.value || 'OpenAI Responses';
      const id = 'r' + Date.now();
      const protoId = proto === 'Anthropic Messages' ? 'anthropic_messages' : proto === 'OpenAI Chat Completions' ? 'openai_chat_completions' : 'openai_responses';
      state.routes.push({ id, name, protocol: protoId, protocolLabel: proto, client: '自定义客户端', isDefault: false, members: state.providers.slice(0, 1).map((p, i) => ({ id: p.id, name: p.name, model: p.model, active: i === 0, tag: '协议转换', cond: '无' })), stats: { req: 0, success: '—', latency: '—', cost: '$0.00' } });
      state.routeModes[id] = 'fixed'; state.routeStrategy[id] = 'priority';
      state.selectedRoute = id; state.modal = null; renderOverlay(); toast(`已创建路由配置「${name}」`); render(); break;
    }
    case 'open-route-condition': state.modal = { type: 'conditions', memberId: ds.id }; renderOverlay(); break;
    case 'route-condition-save': {
      const r = route();
      const parts = [];
      if ($('#cond-images')?.checked) parts.push('包含图片');
      if ($('#cond-tools')?.checked) parts.push('包含工具调用');
      if ($('#cond-long')?.checked) parts.push('长文本');
      const ov = $('#cond-model')?.value.trim();
      if (ov) parts.push('模型→' + ov);
      state.routeConditions[r.id] = state.routeConditions[r.id] || {};
      state.routeConditions[r.id][state.modal.memberId] = parts.join('，') || '无';
      state.modal = null; renderOverlay(); toast('路由条件已保存'); render(); break;
    }
    case 'route-condition-clear': {
      const r = route();
      state.routeConditions[r.id] = state.routeConditions[r.id] || {};
      state.routeConditions[r.id][state.modal.memberId] = '无';
      state.modal = null; renderOverlay(); toast('已清除该供应商的条件'); render(); break;
    }
    case 'toggle-open': state.open[ds.key] = !state.open[ds.key]; render(); break;
    case 'setting-toggle':
      state.settings[ds.key] = !state.settings[ds.key];
      toast(`${state.settings[ds.key] ? '已开启' : '已关闭'}`, 'ok');
      render(); break;
    case 'theme-set': state.theme = ds.theme; render(); syncDemoBar(); break;
    case 'log-tab': state.logTab = ds.tab; render(); break;
    case 'log-status': state.logStatus = ds.status; render(); break;
    case 'log-clear-filter': state.logStatus = 'all'; state.logSearch = ''; render(); break;
    case 'log-open': state.logDrawer = ds.id; state.modal = { type: 'log-detail', id: ds.id }; state.logDrawerTab = 'request'; state.logDrawerMode = 'converted'; state.logCodeOpen = false; renderOverlay(); break;
    case 'log-drawer-tab': state.logDrawerTab = ds.tab; renderOverlay(); break;
    case 'log-drawer-mode': state.logDrawerMode = ds.mode; renderOverlay(); break;
    case 'toggle-log-code': state.logCodeOpen = !state.logCodeOpen; renderOverlay(); break;
    case 'log-export': toast('复现包已导出（默认脱敏，不含 API Key）'); break;
    case 'log-sync':
      toast('同步完成：扫描 3 个目录，新增 12 条记录（原型演示）');
      break;
    case 'log-clear-open': confirmThen('清除请求日志', '清除后无法恢复，会话历史不会被删除。', '清除日志', 'log-clear', {}, true); break;
    case 'session-filter': state.sessionFilter = ds.filter; render(); break;
    case 'session-select': state.selectedSession = ds.id; state.approvalResolved = null; render(); break;
    case 'session-approve': state.approvalResolved = ds.decision; toast(ds.decision === 'approve' ? '已批准一次' : '已拒绝'); render(); break;
    case 'session-send': toast('指令已发送到 CodeLeveler（原型演示）'); break;
    case 'session-stop': toast('已请求停止当前任务（原型演示）', 'warn'); break;
    case 'session-refresh': toast('会话列表已刷新'); break;
    case 'open-session-new': state.modal = { type: 'session-new' }; renderOverlay(); break;
    case 'session-new-submit': {
      const title = $('#sn-input')?.value.trim() || '新的 CodeLeveler 会话';
      state.sessions.unshift({ id: 's' + Date.now(), title: title.slice(0, 20), agent: 'CodeLeveler', project: $('#sn-cwd')?.value || '/workspace/AgentGate', updated: '刚刚', status: 'running', runtime: 'online', summary: '等待执行', messages: [{ who: 'user', text: title }] });
      state.selectedSession = state.sessions[0].id; state.modal = null; renderOverlay(); toast('已创建 CodeLeveler 会话'); render(); break;
    }
    case 'client-select': state.selectedClient = ds.id; render(); break;
    case 'client-apply-open': state.modal = { type: 'client-apply', id: ds.id }; renderOverlay(); break;
    case 'client-apply-confirm': {
      const id = ds.id;
      state.modal = { type: 'confirm', title: '应用到客户端', message: '写入配置文件并备份原始密钥。继续？', confirmLabel: '确认应用', action: 'client-apply', payload: { id } };
      renderOverlay(); break;
    }
    case 'client-toggle-profile': state.clientApplied[ds.id] = false; toast('已切换回官方配置（原型演示）'); render(); break;
    case 'client-test-connection': toast('连接测试通过：配置、网关、供应商可用；客户端进程未运行（原型演示）'); break;
    case 'agw-test-agent': state.modal = 'agw-tested'; toast('Codex 测试连接成功（842ms）'); render(); renderOverlay(); break;
    case 'agw-config-mcp': {
      const id = ds.id;
      confirmThen(`配置 ${id} 的 MCP`, `将写入 MuxLayer MCP 配置，使 ${id} 能调用本机 Codex / Claude Code。`, '配置 MCP', 'agw-config-mcp-confirm', { id });
      break;
    }
    case 'agw-config-mcp-confirm': break;
    case 'agw-remove-mcp': state.mcpConfigured = false; toast('已移除 MCP 配置'); render(); break;
    case 'agw-start-service': toast('Agent 服务已启动'); break;
    case 'agw-stop-service':
      if (state.mode === 'running') confirmThen('停止 Agent 服务', '当前有 1 个任务正在运行，停止服务会中断该任务。', '停止服务', 'agw-stop-confirm', {}, true);
      else toast('Agent 服务已停止', 'warn');
      break;
    case 'agw-restart-service':
      confirmThen('重启 Agent 服务', state.mode === 'running' ? '当前有 1 个任务正在运行，重启会中断该任务。' : '重启不会丢失会话历史。', '重启', 'agw-restart-confirm');
      break;
    case 'ext-tab': state.tabs.ext = ds.tab; render(); break;
    case 'instr-scope': state.instructionScope = ds.scope; state.instructionsDirty = false; render(); break;
    case 'instr-save': state.instructionsDirty = false; toast('全局指令已保存，已创建回滚快照'); render(); break;
    case 'mcp-filter': state.extFilter = ds.filter; render(); break;
    case 'open-mcp-add': state.modal = { type: 'mcp-add' }; renderOverlay(); break;
    case 'mcp-add-submit': {
      const name = $('#mc-name')?.value.trim();
      const cmd = $('#mc-cmd')?.value.trim();
      let bad = false;
      if (!name) { const e = $('#mc-err-name'); if (e) e.style.display = 'block'; bad = true; }
      if (!cmd) { const e = $('#mc-err-cmd'); if (e) e.style.display = 'block'; bad = true; }
      if (bad) return;
      state.mcpServers.push({ id: 'm' + Date.now(), name, cmd, clients: [$('#mc-client')?.value || 'Codex'], env: ($('#mc-env')?.value || '').split('\n').map((x) => x.split('=')[0]).filter(Boolean), status: 'valid', note: '' });
      state.modal = null; renderOverlay(); toast(`已添加 MCP server「${name}」`); render(); break;
    }
    case 'mcp-sync':
      confirmThen('同步 MCP server', '将把该 server 同步到其他已启用的客户端（Codex / Claude Code）。目标客户端可在下一步选择。', '同步', 'mcp-sync-confirm', { id: ds.id });
      break;
    case 'mcp-delete': {
      const s = state.mcpServers.find((x) => x.id === ds.id);
      if (s) confirmThen('删除 MCP server', `将从 ${s.clients.join('、')} 删除「${s.name}」。可在确认前取消。`, '删除', 'mcp-delete', { id: s.id }, true);
      break;
    }
    case 'skill-toggle': {
      const s = state.skills.find((x) => x.id === ds.id);
      if (s) { s.enabled = !s.enabled; toast(s.enabled ? '技能已启用' : '技能已禁用'); render(); }
      break;
    }
    case 'skill-delete': {
      const s = state.skills.find((x) => x.id === ds.id);
      if (s) confirmThen('删除技能', `删除「${s.name}」？此操作不可撤销。`, '删除', 'skill-delete', { id: s.id }, true);
      break;
    }
    case 'diag-run':
      state.diagBusy = true; render();
      setTimeout(() => { state.diagBusy = false; state.diagRan = true; toast('自检完成：7 通过 · 2 警告'); render(); }, 800);
      break;
    case 'diag-export': toast('诊断包已导出（脱敏，最近 50 条日志）'); break;
    case 'settings-tab': state.tabs.settings = ds.tab; render(); break;
    case 'pet-select': state.settings.petType = ds.id; render(); break;
    case 'confirm-token-regen': confirmThen('重新生成令牌', '旧令牌会立即失效，使用旧令牌的客户端需要重新应用配置或重启。', '重新生成', 'token-regen', {}, true); break;
    case 'pricing-delete': confirmThen('删除模型价格', '删除后该模型请求将显示为未定价。', '删除', 'pricing-delete', { id: ds.id }, true); break;
    case 'quick-next': {
      const k = $('#qs-key')?.value.trim();
      if (!k) { state.quickErr = true; render(); return; }
      state.quickErr = false; state.quickStep = 2; render(); break;
    }
    case 'quick-back': state.quickStep = 1; render(); break;
    case 'quick-start': state.quickStep = 3; state.gatewayRunning = true; toast('配置完成：供应商、客户端与网关已就绪'); render(); break;
    case 'confirm-run': runConfirmAction(state.modal); break;
    default: break;
  }
}

/* ── Events ── */
document.addEventListener('click', (e) => {
  const el = e.target.closest('[data-action]');
  if (!el) return;
  const action = el.dataset.action;
  if (action === 'overlay-close') { if (e.target !== el) return; }
  handleAction(action, el.dataset, el, e);
});

document.addEventListener('input', (e) => {
  const t = e.target;
  if (t.dataset.input === 'provider-search') {
    state.providerSearch = t.value;
    const root = $('#page-root');
    if (root) { const pos = t.selectionStart; render(); const ne = $('#provider-search'); if (ne) { ne.focus(); try { ne.setSelectionRange(pos, pos); } catch {} } }
  } else if (t.dataset.input === 'instructions') {
    state.instructionsText = t.value;
    if (!state.instructionsDirty) {
      state.instructionsDirty = true;
      const btn = $('#instr-save'); if (btn) btn.disabled = false;
      const st = $('#instr-status'); if (st) { st.textContent = '有未保存修改'; st.className = 'tag warn'; }
    }
  } else if (t.dataset.input === 'log-search') {
    state.logSearch = t.value;
    const root = $('#page-root');
    if (root) {
      const rows = root.querySelectorAll('tbody tr');
      const q = t.value.toLowerCase();
      rows.forEach((tr) => { if (tr.querySelector('td')) tr.style.display = (!q || tr.textContent.toLowerCase().includes(q)) ? '' : 'none'; });
    }
  } else if (t.dataset.input === 'mcp-search') {
    state.mcpQuery = t.value;
    const pos = t.selectionStart;
    render();
    const ne = document.querySelector('[data-input="mcp-search"]');
    if (ne) { ne.focus(); try { ne.setSelectionRange(pos, pos); } catch {} }
  } else if (t.dataset.input === 'cmdk') {
    const list = $('#cmdk-list'); if (list) list.innerHTML = cmdkItems(t.value);
  }
});

document.addEventListener('change', (e) => {
  const t = e.target;
  if (t.dataset.select === 'route-strategy') {
    const r = state.routes.find((x) => x.id === state.selectedRoute);
    if (r) { state.routeStrategy[r.id] = t.value; toast('候选排序已更新'); }
  } else if (t.dataset.select === 'route-add') {
    state.routeAddSel = t.value; render();
  } else if (t.dataset.quickClient) {
    state.quickClients[t.dataset.quickClient] = t.checked;
  }
});

document.addEventListener('keydown', (e) => {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
    e.preventDefault();
    state.modal = state.modal?.type === 'cmdk' ? null : { type: 'cmdk' };
    renderOverlay();
  } else if (e.key === 'Escape') {
    if (state.modal) { state.modal = null; state.providerTest = 'idle'; renderOverlay(); }
  } else if (e.key === 'Enter' && state.modal?.type === 'provider-add') {
    const active = document.activeElement;
    if (active && active.tagName !== 'BUTTON') handleAction('provider-submit', { mode: state.providerModal }, null, e);
  } else if (e.key === 'Enter' && state.modal?.type === 'cmdk') {
    const first = $('#cmdk-list .cmdk-item');
    if (first) first.click();
  }
});

/* Demo bar controls */
function syncDemoBar() {
  document.querySelectorAll('[data-theme-set]').forEach((b) => b.classList.toggle('on', b.dataset.themeSet === state.theme));
  document.querySelectorAll('[data-viewport]').forEach((b) => b.classList.toggle('on', b.dataset.viewport === state.viewport));
  $('#mode-select').value = state.mode;
}
document.querySelectorAll('[data-theme-set]').forEach((b) => b.addEventListener('click', () => { state.theme = b.dataset.themeSet; render(); syncDemoBar(); }));
document.querySelectorAll('[data-viewport]').forEach((b) => b.addEventListener('click', () => { state.viewport = b.dataset.viewport; $('#stage').style.setProperty('--stage-w', state.viewport + 'px'); syncDemoBar(); }));
$('#mode-select').addEventListener('change', (e) => setMode(e.target.value));

function render() {
  const app = $('#app');
  app.dataset.theme = state.theme;
  document.body.dataset.theme = state.theme;
  app.innerHTML = renderShell();
  if (state.modal) renderOverlay();
}

/* URL parameters for reproducible screenshots:
   ?clean=1&page=logs&theme=dark&mode=running&viewport=1024&modal=... */
function initFromQuery() {
  const q = new URLSearchParams(location.search);
  if (q.get('clean') === '1') document.body.classList.add('clean');
  if (q.get('theme')) state.theme = q.get('theme');
  if (q.get('mode')) { state.mode = q.get('mode'); if (state.mode === 'running') state.gatewayRunning = true; }
  if (q.get('viewport')) { state.viewport = q.get('viewport'); }
  if (q.get('page') && PAGES[q.get('page')]) state.page = q.get('page');
  if (q.get('tab')) { if (state.page === 'logs') state.logTab = q.get('tab'); if (state.page === 'extensions') state.tabs.ext = q.get('tab'); if (state.page === 'settings') state.tabs.settings = q.get('tab'); }
  if (q.get('modal') === 'provider-add') { state.modal = { type: 'provider-add' }; state.providerModal = q.get('pmode') || 'quick'; }
  if (q.get('modal') === 'provider-detail') { state.modal = { type: 'provider-detail', id: q.get('id') || 'deepseek' }; }
  if (q.get('modal') === 'log-detail') { state.modal = { type: 'log-detail', id: q.get('id') || 'req_0280' }; state.logDrawerTab = 'request'; state.logDrawerMode = 'converted'; }
  if (q.get('modal') === 'cmdk') state.modal = { type: 'cmdk' };
  if (q.get('modal') === 'route-template') state.modal = { type: 'route-template' };
  if (q.get('modal') === 'route-create') state.modal = { type: 'route-create' };
  if (q.get('modal') === 'mcp-add') state.modal = { type: 'mcp-add' };
  if (q.get('open') === 'gatewayAdv') state.open.gatewayAdv = true;
  if (q.get('open') === 'agwAdv') state.open.agwAdv = true;
  if (q.get('step')) state.quickStep = Number(q.get('step'));
  $('#stage').style.setProperty('--stage-w', state.viewport + 'px');
}

initFromQuery();
render();
syncDemoBar();
