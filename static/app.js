/* CodeArts2API 控制台
   结构：常量 → 工具 → 状态 → 数据 → 派生 → 渲染 → 动作 → 路由 → 事件 → 启动。
   渲染层只输出 app.css 里定义的那套组件：page-head / panel / kpis /
   prov-card / chip / segmented / meter / log-row，页面之间不再各写一套。 */
(function () {
  'use strict';

  const $ = (sel, root) => (root || document).querySelector(sel);
  const $$ = (sel, root) => Array.from((root || document).querySelectorAll(sel));
  const isAndroid = document.documentElement.dataset.platform === 'android';

  // ───────── 常量 ─────────

  const ROUTES = ['overview', 'accounts', 'models', 'usage', 'huawei', 'connect'];
  const ROUTE_TITLES = {
    overview: '概览',
    accounts: '账号',
    models: '模型',
    usage: '用量',
    huawei: '额度与签到',
    connect: '客户端接入',
  };
  // 旧地址兼容：#quota / #checkin 落到「额度与签到」的对应页签。
  const ROUTE_ALIASES = { quota: ['huawei', 'quota'], checkin: ['huawei', 'checkin'] };

  const GLYPH = { codearts: 'C', workbuddy: 'W', trae: 'T', raccoon: 'R' };
  const SHORT = { codearts: '华为云', workbuddy: 'WorkBuddy', trae: 'Trae', raccoon: '小浣熊' };

  // 后端没给 /api/providers 时的内置表，字段与接口一致。
  const PROVIDER_FALLBACK = [
    { id: 'codearts', label: '华为云 CodeArts', prefix: '', auth: 'aksk', oauth: true, quota: true, checkin: true, sites: [] },
    { id: 'workbuddy', label: 'WorkBuddy / CodeBuddy', prefix: 'wb', auth: 'token', oauth: true, quota: false, checkin: false,
      sites: [{ value: '', label: '默认' }, { value: 'domestic', label: '国内版' }, { value: 'intl', label: '国际版' }] },
    { id: 'trae', label: 'Trae', prefix: 'trae', auth: 'token', oauth: true, quota: false, checkin: false,
      sites: [{ value: '', label: '默认' }, { value: 'cn', label: '国内版' }, { value: 'intl', label: '国际版' }] },
    { id: 'raccoon', label: '商汤小浣熊', prefix: 'raccoon', auth: 'token', oauth: true, quota: false, checkin: false, sites: [] },
  ];

  const ICON = {
    copy: '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>',
    check: '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6L9 17l-5-5"/></svg>',
    trash: '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M8 6V4h8v2"/><path d="M19 6l-1 14H6L5 6"/><path d="M10 11v6M14 11v6"/></svg>',
    edit: '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4z"/></svg>',
    pulse: '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 12h-4l-3 9L9 3l-3 9H2"/></svg>',
  };

  const OAUTH_STORE = 'ca-oauth';

  // ───────── 工具 ─────────

  function escapeHtml(value) {
    return String(value == null ? '' : value)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  // MxToast / MxModal.confirm 都用 innerHTML 渲染文案，而文案里会带上账号 id
  // 和上游错误文本，所以统一转义后再交给组件。
  function toast(kind, msg) {
    if (window.MxToast && typeof MxToast[kind] === 'function') {
      MxToast[kind](escapeHtml(msg));
    } else {
      console.log('[' + kind + ']', msg);
    }
  }

  async function api(path, opts) {
    const resp = await fetch(path, Object.assign({ headers: { 'Content-Type': 'application/json' } }, opts || {}));
    const text = await resp.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch (_) { data = { raw: text }; }
    if (resp.status === 401 && !path.startsWith('/api/access/')) { location.reload(); throw new Error('登录已失效'); }
    if (!resp.ok) throw new Error((data && (data.error || data.message)) || 'HTTP ' + resp.status);
    return data;
  }

  // 只在内容变化时写 innerHTML：20 秒轮询不会打断 hover、焦点，也不会吞掉点击。
  function setHtml(el, html) {
    if (!el || el._html === html) return;
    el._html = html;
    el.innerHTML = html;
  }

  const fmtExact = (n) => Number(n || 0).toLocaleString('en-US');
  const fmtCredit = (n) => Number(n || 0).toLocaleString('en-US', { maximumFractionDigits: 2 });

  function fmtTokens(n) {
    const v = Number(n) || 0;
    if (v >= 1e6) return (v / 1e6).toFixed(2) + 'M';
    if (v >= 1e4) return (v / 1e3).toFixed(1) + 'K';
    return fmtExact(v);
  }

  const fmtContext = (n) => (Number(n) >= 1000 ? Math.round(Number(n) / 1000) + 'K' : String(n || '—'));

  function fmtDuration(ms) {
    const s = Math.max(0, Math.round((Number(ms) || 0) / 1000));
    if (s < 60) return s + ' 秒';
    const m = Math.floor(s / 60);
    if (m < 60) return m + ' 分' + (s % 60 ? ' ' + (s % 60) + ' 秒' : '');
    const h = Math.floor(m / 60);
    return h + ' 小时' + (m % 60 ? ' ' + (m % 60) + ' 分' : '');
  }

  function fmtIdle(ms) {
    if (ms == null) return '未使用';
    const s = Math.round(Number(ms) / 1000);
    if (s < 60) return s + ' 秒前';
    if (s < 3600) return Math.round(s / 60) + ' 分钟前';
    if (s < 86400) return Math.round(s / 3600) + ' 小时前';
    return Math.round(s / 86400) + ' 天前';
  }

  function fmtLatency(ms) {
    const v = Number(ms) || 0;
    return v >= 1000 ? (v / 1000).toFixed(2) + ' s' : Math.round(v) + ' ms';
  }

  function fmtClock(ts) {
    return new Date((Number(ts) || 0) * 1000).toLocaleTimeString('zh-CN', { hour12: false });
  }

  function fmtDateTime(ts) {
    return new Date((Number(ts) || 0) * 1000).toLocaleString('zh-CN', { hour12: false });
  }

  function fmtUntil(ts) {
    const d = Number(ts) - Date.now() / 1000;
    if (d <= 0) return '已过期';
    return fmtDuration(d * 1000) + '后到期';
  }

  async function copyText(text) {
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch (_) { /* 退回到 execCommand */ }
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.setAttribute('readonly', '');
    ta.style.cssText = 'position:fixed;left:-9999px;top:0;opacity:0';
    document.body.appendChild(ta);
    ta.select();
    let ok = false;
    try { ok = document.execCommand('copy'); } catch (_) { ok = false; }
    document.body.removeChild(ta);
    return ok;
  }

  const copyBtn = (text, label) =>
    `<button class="icon-btn" data-copy="${escapeHtml(text)}" title="${escapeHtml(label || '复制')}" aria-label="${escapeHtml(label || '复制')}">${ICON.copy}</button>`;

  // ───────── 状态 ─────────

  const state = {
    route: 'overview',
    tab: 'quota',
    providerFilter: 'all',
    providers: PROVIDER_FALLBACK,
    status: null,
    statusError: null,
    rotation: null,
    overviewUsage: null,
    recent: null,
    usage: null,
    usageHours: 24,
    usageView: 'model',
    quota: null,
    checkin: null,
    checkinLast: null,
    modelQuery: '',
    modelChannel: 'all',
    selectedModel: '',
    testResult: null,
    testing: false,
    snippet: 'curl',
    probes: {},
    syncBusy: {},
    sitePick: {},
    mutating: 0,
    editing: null,
    oauth: null,
    oauthTimer: null,
    tick: 0,
  };

  // ───────── 数据 ─────────

  async function loadProviders() {
    try {
      const data = await api('/api/providers');
      if (Array.isArray(data.providers) && data.providers.length) state.providers = data.providers;
    } catch (_) { /* 旧版本后端没有这个接口：用内置表 */ }
  }

  async function loadStatus(silent) {
    try {
      state.status = await api('/api/status');
      state.statusError = null;
    } catch (e) {
      const first = !state.statusError;
      state.statusError = e.message;
      if (!silent || first) toast('error', '读取状态失败：' + e.message);
    }
    renderAll();
  }

  async function loadRotation() {
    try { state.rotation = await api('/api/rotation'); } catch (_) { /* 用 status 里的同名字段兜底 */ }
  }

  async function loadOverviewUsage() {
    try {
      const [usage, recent] = await Promise.all([
        api('/api/usage?hours=24&bucket=hour'),
        api('/api/usage/recent?hours=24'),
      ]);
      state.overviewUsage = usage;
      state.recent = recent;
    } catch (_) { /* 概览上的用量只是辅助信息，失败不打扰 */ }
    if (state.route === 'overview') renderOverview();
  }

  async function loadUsage() {
    const hours = state.usageHours;
    try {
      const [usage, recent] = await Promise.all([
        api('/api/usage?hours=' + hours + '&bucket=' + (hours <= 48 ? 'hour' : 'day')),
        api('/api/usage/recent?hours=' + hours),
      ]);
      if (state.usageHours !== hours) return;
      state.usage = usage;
      state.recent = recent;
    } catch (e) {
      toast('error', '用量加载失败：' + e.message);
    }
    if (state.route === 'usage') renderUsage();
  }

  async function loadQuota(forceRefresh) {
    const btn = forceRefresh ? $('#refreshQuotaBtn') : null;
    if (btn) { btn.disabled = true; btn.textContent = '刷新中…'; }
    try {
      if (forceRefresh) {
        await api('/api/quota/refresh', { method: 'POST' });
        toast('success', '额度已刷新');
      }
      state.quota = await api('/api/quota');
    } catch (e) {
      toast('error', '额度加载失败：' + e.message);
    } finally {
      if (btn) { btn.disabled = false; btn.textContent = '刷新额度'; }
    }
    if (state.route === 'huawei') renderHuawei();
  }

  async function loadCheckin() {
    try {
      const [status, last] = await Promise.all([api('/api/checkin/status'), api('/api/checkin/last')]);
      state.checkin = status;
      state.checkinLast = last;
    } catch (e) {
      toast('error', '签到状态加载失败：' + e.message);
    }
    if (state.route === 'huawei') renderHuawei();
  }

  async function runCheckin() {
    const btn = $('#runCheckinBtn');
    if (btn) { btn.disabled = true; btn.textContent = '签到中…'; }
    try {
      const data = await api('/api/checkin/run', { method: 'POST' });
      const first = (data.accounts || [])[0];
      toast(data.ok ? 'success' : 'error', (first && first.message) || '已触发签到');
      await loadCheckin();
      await loadStatus(true);
    } catch (e) {
      toast('error', '签到失败：' + e.message);
    } finally {
      if (btn) { btn.disabled = false; btn.textContent = '立即签到'; }
    }
  }

  async function loadAccessSettings() {
    try {
      const s = await api('/api/access/settings');
      $('#lanEnabled').checked = !!s.lan;
      $('#lanListen').textContent = s.listen || '—';
      $('#lanStatus').textContent = s.restart_required ? '已保存。重启服务后生效，请记下 API Key 和管理密码。' : '';
      if (s.api_key) {
        $('#connKey').textContent = s.api_key;
        $('#connKeyHint').textContent = '已启用 API Key 校验，客户端必须携带上面的 Key。';
      } else {
        $('#connKey').textContent = 'codearts';
        $('#connKeyHint').textContent = 'API Key 可填任意非空字符串；代理不校验它，实际鉴权由上游账号完成。';
      }
      if (s.has_admin_password) $('#lanPassword').placeholder = '管理密码（留空则不修改）';
      const session = await api('/api/access/session');
      $('#logoutBtn').hidden = !session.protected;
    } catch (e) {
      $('#lanStatus').textContent = '读取访问设置失败：' + e.message;
    }
    renderConnect();
  }

  async function saveAccessSettings() {
    const lan = $('#lanEnabled').checked;
    const password = $('#lanPassword').value;
    if (lan && !password && !$('#lanPassword').placeholder.includes('不修改')) {
      return toast('warning', '开启局域网访问需要设置管理密码');
    }
    try {
      const result = await api('/api/access/settings', {
        method: 'POST',
        body: JSON.stringify({
          lan,
          password: password || null,
          current_password: $('#lanCurrentPassword').value || null,
        }),
      });
      $('#lanStatus').textContent = '已保存。重启服务后生效，请记下 API Key 和管理密码。';
      $('#lanPassword').value = '';
      $('#lanCurrentPassword').value = '';
      if (result.api_key) $('#connKey').textContent = result.api_key;
      toast('success', '访问设置已保存，请重启服务');
    } catch (e) {
      toast('error', '保存失败：' + e.message);
    }
  }

  async function logoutAdmin() {
    try { await api('/api/access/logout', { method: 'POST' }); } catch (_) { /* 已经失效 */ }
    location.reload();
  }

  async function loadMobileConnection() {
    try {
      const m = await api('/api/mobile');
      $('#mobileDataRow').hidden = false;
      $('#mobileDataDir').textContent = m.data_dir || '';
      if (m.api_key) $('#connKey').textContent = m.api_key;
      $('#connNetworkHint').innerHTML = '本应用仅在本机监听（' + escapeHtml(m.listen || '127.0.0.1') + '）。'
        + '如需局域网访问，在 <code>CodeArts/.env</code> 设置 <code>CODEARTS_PROXY_HOST=0.0.0.0</code> 后重启应用。';
    } catch (e) {
      toast('error', '读取连接信息失败：' + e.message);
    }
    renderConnect();
  }

  // ───────── 派生 ─────────

  function prov(id) {
    return state.providers.find((p) => p.id === id) || { id, label: id, auth: 'token', sites: [] };
  }

  const glyph = (id) => `<span class="glyph p-${id}">${GLYPH[id] || '?'}</span>`;
  const glyphSm = (id) => `<span class="glyph sm p-${id}">${GLYPH[id] || '?'}</span>`;

  function visibleProviders() {
    return state.providerFilter === 'all'
      ? state.providers
      : state.providers.filter((p) => p.id === state.providerFilter);
  }

  // 与后端 Provider::from_model 同一套前缀规则。
  function providerOfModel(id) {
    const m = String(id || '').match(/^([a-z0-9]+)\//);
    const pre = m ? m[1] : '';
    if (pre === 'wb' || pre === 'workbuddy' || pre === 'codebuddy' || pre === 'cb') return 'workbuddy';
    if (pre === 'trae') return 'trae';
    if (pre === 'raccoon' || pre === 'xhx' || pre === 'sensetime') return 'raccoon';
    return 'codearts';
  }

  const accountsOf = (pid) => ((state.status && state.status.accounts) || []).filter((a) => a.provider === pid);
  const modelsOf = (pid) => ((state.status && state.status.models) || []).filter((m) => providerOfModel(m.id) === pid);
  const healthOf = (id) => (state.status && state.status.health && state.status.health[id]) || null;
  const rotationOf = (id) => (((state.status && state.status.rotation && state.status.rotation.accounts) || []).find((r) => r.id === id)) || null;
  const oauthIdentity = (id) => ((state.status && state.status.oauth) || []).find((o) => o.user_id === id) || null;

  // 32 位 hex 的账号 id 扫读成本太高：主标题优先用上游用户名，其次才是截断的 id。
  function acctLabel(a) {
    const id = oauthIdentity(a.id);
    if (id && id.user_name) return id.user_name;
    return String(a.id || '').slice(0, 10);
  }
  const acctShort = (id) => String(id || '').slice(0, 8) + '…';

  function siteLabel(pid, site) {
    const p = prov(pid);
    const hit = (p.sites || []).find((s) => s.value === (site || ''));
    return hit ? hit.label : site || '';
  }

  function providerLoad(pid) {
    let inFlight = 0;
    let limit = 0;
    let cooling = 0;
    accountsOf(pid).forEach((a) => {
      const h = healthOf(a.id);
      if (!h) return;
      inFlight += h.in_flight || 0;
      limit += h.limit || 0;
      if (h.cooldown_remaining > 0) cooling += 1;
    });
    return { inFlight, limit, cooling };
  }

  function providerState(pid) {
    const accounts = accountsOf(pid);
    if (!accounts.length) return { kind: 'off', text: '未接入' };
    const enabled = accounts.filter((a) => a.enabled);
    if (!enabled.length) return { kind: 'warn', text: '全部停用' };
    const cooling = providerLoad(pid).cooling;
    if (cooling) return { kind: 'warn', text: cooling + ' 个冷却中' };
    return { kind: 'ok', text: '正常' };
  }

  const stateBadge = (st) => `<span class="mx-badge mx-badge-${st.kind === 'ok' ? 'success' : st.kind === 'warn' ? 'warning' : 'neutral'}">${escapeHtml(st.text)}</span>`;

  // 统一的提供商面板：面板头 = 标记 + 名称 + 摘要 + 动作。
  function psec(p, meta, actions, body, opts) {
    const o = opts || {};
    return `<section class="panel p-${p.id}">
      <div class="panel-head">
        <div class="panel-title">${glyph(p.id)}<span>${escapeHtml(p.label)}</span></div>
        ${meta ? `<div class="panel-meta">${meta}</div>` : ''}
        ${actions ? `<div class="panel-tools">${actions}</div>` : ''}
      </div>
      <div class="panel-body${o.flush ? ' flush' : ''}">${body}</div>
      ${o.note ? `<div class="panel-foot">${o.note}</div>` : ''}
    </section>`;
  }

  const loadingCard = (text) => `<div class="panel"><div class="panel-body"><div class="empty">${escapeHtml(text || '正在加载…')}</div></div></div>`;

  const kpi = (label, value, sub) => `<div class="kpi">
    <div class="kpi-label">${escapeHtml(label)}</div>
    <div class="kpi-value">${value}</div>
    ${sub ? `<div class="kpi-sub">${sub}</div>` : ''}
  </div>`;

  // ───────── 渲染：外壳 ─────────

  function renderChrome() {
    const s = state.status;
    const sum = (s && s.summary) || {};
    let text = '连接中';
    let cls = 'mx-badge mx-badge-neutral';
    if (state.statusError) { text = '连接失败'; cls = 'mx-badge mx-badge-error'; }
    else if (s) {
      if (!sum.account_count) { text = '未配置账号'; cls = 'mx-badge mx-badge-warning'; }
      else if (!sum.enabled_count) { text = '账号全部停用'; cls = 'mx-badge mx-badge-warning'; }
      else { text = sum.enabled_count + ' 账号 · ' + sum.model_count + ' 模型'; cls = 'mx-badge mx-badge-success'; }
    }
    const badge = $('#poolBadge');
    const badgeMobile = $('#poolBadgeMobile');
    if (badge) { badge.className = cls; badge.textContent = text; }
    if (badgeMobile) {
      badgeMobile.className = cls;
      badgeMobile.textContent = s && !state.statusError ? (sum.enabled_count || 0) + ' 账号' : text;
    }

    const refresh = $('#refreshBtn');
    if (refresh) refresh.hidden = state.route === 'connect' || state.route === 'huawei';

    // 顶栏端点
    const listen = sum.listen || '127.0.0.1:8787';
    const base = 'http://' + listen + '/v1';
    const chipValue = $('#topEndpointValue');
    if (chipValue) {
      chipValue.textContent = base;
      const chip = $('#topEndpoint');
      if (chip) chip.dataset.copy = base;
    }

    // 侧边栏底部的提供商状态
    const rail = $('#providerRail');
    if (rail) {
      setHtml(rail, state.providers.map((p) => {
        const st = providerState(p.id);
        const n = accountsOf(p.id).length;
        return `<button class="up-row" data-rail="${p.id}" title="${escapeHtml(p.label)}">
          <span class="up-dot ${st.kind}"></span><span class="up-name">${escapeHtml(SHORT[p.id] || p.label)}</span><span class="up-count">${n || '—'}</span>
        </button>`;
      }).join(''));
    }

    // 各页页头的筛选条
    const total = (s && s.accounts ? s.accounts.length : 0);
    const chips = [`<button class="chip${state.providerFilter === 'all' ? ' active' : ''}" data-pick="all"><span>全部</span><b>${total}</b></button>`]
      .concat(state.providers.map((p) => {
        const n = accountsOf(p.id).length;
        return `<button class="chip p-${p.id}${state.providerFilter === p.id ? ' active' : ''}${n ? '' : ' is-empty'}" data-pick="${p.id}">
          <i></i><span>${escapeHtml(SHORT[p.id] || p.label)}</span><b>${n}</b>
        </button>`;
      })).join('');
    $$('[data-pfilter]').forEach((el) => setHtml(el, chips));
  }

  // ───────── 渲染：概览 ─────────

  function renderOverview() {
    const body = $('#overviewBody');
    const s = state.status;
    if (!s) { setHtml(body, loadingCard(state.statusError ? '读取状态失败：' + state.statusError : '正在连接服务…')); return; }

    const sum = s.summary || {};
    const listen = sum.listen || '127.0.0.1:8787';
    const base = 'http://' + listen + '/v1';
    let inFlight = 0;
    let limit = 0;
    state.providers.forEach((p) => { const l = providerLoad(p.id); inFlight += l.inFlight; limit += l.limit; });
    const u = state.overviewUsage ? state.overviewUsage.summary || {} : null;

    let html = `<div class="endpoint">
      <div class="endpoint-main">
        <div class="endpoint-label">代理端点</div>
        <div class="endpoint-url"><span>${escapeHtml(base)}</span>${copyBtn(base, '复制 Base URL')}</div>
      </div>
      <div class="endpoint-state">${sum.enabled_count ? '<span class="mx-badge mx-badge-success">本地运行中</span>' : '<span class="mx-badge mx-badge-warning">等待接入账号</span>'}</div>
    </div>`;

    html += `<div class="kpis">
      ${kpi('启用账号', `${sum.enabled_count || 0}<small> / ${sum.account_count || 0}</small>`)}
      ${kpi('可用模型', String(sum.model_count || 0))}
      ${kpi('在途 / 并发上限', `${inFlight}<small> / ${limit || sum.concurrency_limit || 0}</small>`)}
      ${kpi('24 小时请求', u ? fmtExact(u.requests) : '—', u ? '成功率 ' + Math.round((u.ok_requests || 0) / (u.requests || 1) * 100) + '%' : '')}
      ${kpi('24 小时 tokens', u ? fmtTokens(u.total_tokens) : '—', u ? fmtExact(u.total_tokens) : '')}
    </div>`;

    html += `<div class="prov-cards">${visibleProviders().map(providerCardHtml).join('')}</div>`;

    // 账号池
    const rot = s.rotation || {};
    const poolBody = visibleProviders().map((p) => poolGroupHtml(p, rot)).join('');
    html += `<section class="panel">
      <div class="panel-head">
        <div class="panel-title">账号池</div>
        <div class="panel-meta"><span class="mx-badge mx-badge-info">${escapeHtml(rot.strategy_label || '负载均衡')}</span></div>
        <div class="panel-tools"><a class="mx-btn mx-btn-sm mx-btn-ghost" href="#accounts" data-go="accounts">管理账号</a></div>
      </div>
      <div class="panel-body flush">${poolBody || '<div class="empty">当前筛选下没有账号</div>'}</div>
    </section>`;

    // 最近请求
    const records = (state.recent && state.recent.records) || [];
    html += `<section class="panel">
      <div class="panel-head">
        <div class="panel-title">最近请求</div>
        <div class="panel-tools"><a class="mx-btn mx-btn-sm mx-btn-ghost" href="#usage" data-go="usage">查看全部</a></div>
      </div>
      <div class="panel-body flush">${records.length
        ? records.slice(0, 8).map((r) => feedRowHtml(r, true)).join('')
        : '<div class="empty">还没有请求记录。在客户端里用上面的端点发一次请求试试。</div>'}</div>
    </section>`;

    setHtml(body, html);
  }

  function providerCardHtml(p) {
    const accounts = accountsOf(p.id);
    const enabled = accounts.filter((a) => a.enabled);
    const st = providerState(p.id);
    const load = providerLoad(p.id);
    const models = modelsOf(p.id).length;

    if (!accounts.length) {
      return `<div class="prov-card is-empty p-${p.id}">
        <div class="prov-head">
          ${glyph(p.id)}
          <div class="prov-id"><div class="prov-name">${escapeHtml(p.label)}</div><div class="prov-sub">未接入</div></div>
          ${stateBadge(st)}
        </div>
        <p class="prov-note">登录授权后会自动拉取模型目录并加入轮换。</p>
        <div class="prov-foot">
          <div class="prov-actions">
            <button class="mx-btn mx-btn-sm mx-btn-primary" data-login="${p.id}">登录</button>
            <button class="mx-btn mx-btn-sm mx-btn-ghost" data-add="${p.id}">手动添加</button>
          </div>
        </div>
      </div>`;
    }

    let credit = 0;
    let known = 0;
    if (p.id === 'codearts') {
      accounts.forEach((a) => {
        const r = rotationOf(a.id);
        if (r && r.credit_remain != null) { credit += r.credit_remain; known += 1; }
      });
    }
    const foot = p.id === 'codearts'
      ? (known ? '剩余 credit ' + fmtCredit(credit) : 'credit 尚未刷新')
      : '按 token 计费';

    return `<div class="prov-card p-${p.id}">
      <div class="prov-head">
        ${glyph(p.id)}
        <div class="prov-id"><div class="prov-name">${escapeHtml(p.label)}</div><div class="prov-sub">${escapeHtml(foot)}</div></div>
        ${stateBadge(st)}
      </div>
      <div class="prov-stats">
        <div class="prov-stat"><b>${enabled.length}<small> / ${accounts.length}</small></b><span>启用账号</span></div>
        <div class="prov-stat"><b>${models}</b><span>模型</span></div>
        <div class="prov-stat"><b>${load.inFlight}<small> / ${load.limit || '—'}</small></b><span>在途 / 上限</span></div>
      </div>
      <div class="prov-foot">
        <div class="prov-actions">
          <button class="mx-btn mx-btn-sm mx-btn-ghost" data-go="accounts" data-provider="${p.id}">管理账号</button>
          ${accounts.length ? `<button class="mx-btn mx-btn-sm mx-btn-ghost" data-go="models" data-provider="${p.id}">模型</button>` : ''}
        </div>
      </div>
    </div>`;
  }

  function poolGroupHtml(p, rot) {
    const accounts = accountsOf(p.id);
    if (!accounts.length) return '';
    const entries = (rot.accounts || []).filter((r) => accounts.some((a) => a.id === r.id));
    const rows = accounts.map((a) => {
      const r = entries.find((e) => e.id === a.id) || { id: a.id, rank: 0 };
      return poolRowHtml(a, r);
    }).join('');
    return `<div class="pool-group">
      <div class="pool-group-head">${glyphSm(p.id)}<span><b>${escapeHtml(p.label)}</b> · ${accounts.length} 个账号</span></div>
      <div class="pool-col-head"><span>顺序</span><span>账号</span><span>在途 / 上限</span><span>最近使用</span><span>${p.id === 'codearts' ? '剩余 credit' : '模型'}</span><span>负载</span></div>
      ${rows}
    </div>`;
  }

  function poolRowHtml(a, r) {
    const h = healthOf(a.id) || {};
    const limit = h.limit || r.limit || 0;
    const inFlight = h.in_flight != null ? h.in_flight : r.in_flight || 0;
    const load = limit ? Math.min(100, Math.round((inFlight / limit) * 100)) : 0;
    const notes = [];
    if (!a.enabled) notes.push('已停用');
    if (r.cooling) notes.push('账号冷却中');
    if (r.model_cooling) notes.push('部分模型冷却中');
    if (r.daily_exhausted) notes.push('今日额度已用尽');
    if (r.consecutive_failures) notes.push('连续失败 ' + r.consecutive_failures + ' 次');
    const third = a.provider === 'codearts'
      ? `<span class="pool-cell pool-c-credit"><b>${r.credit_remain != null ? fmtCredit(r.credit_remain) : '—'}</b></span>`
      : `<span class="pool-cell pool-c-credit"><b>${a.model_count || 0}</b></span>`;
    return `<div class="pool-item">
      <span class="pool-rank">${a.enabled ? '#' + (r.rank + 1) : '—'}</span>
      <span class="pool-who"><span class="pool-name" title="${escapeHtml(a.id)}">${escapeHtml(acctLabel(a))}</span><span class="pool-id">${escapeHtml(acctShort(a.id))}</span></span>
      <span class="pool-cell pool-c-inflight"><b>${inFlight} / ${limit || '—'}</b></span>
      <span class="pool-cell pool-c-idle">${fmtIdle(r.idle_ms)}</span>
      ${third}
      <span class="meter${load >= 80 ? ' warn' : ''}"><i style="width:${load}%"></i></span>
      ${notes.length ? `<span class="pool-note-row">${escapeHtml(notes.join(' · '))}</span>` : ''}
    </div>`;
  }

  // compact = 概览上的前 8 条：通话细节（账号 / token）在窄屏会挤成三行，宽屏也只是一屏噪音，
  // 所以这里只留时间、模型、耗时与结果，完整信息去「用量」页看。
  function feedRowHtml(r, compact) {
    const pid = providerOfModel(r.model);
    const badge = `<span class="mx-badge mx-badge-${r.ok ? 'success' : 'error'}" title="${escapeHtml(r.error || '')}">${r.ok ? '成功' : escapeHtml(r.error || '失败')}</span>`;
    if (compact) {
      return `<div class="log-row log-row-compact">
        <span class="log-time">${fmtClock(r.ts)}</span>
        ${glyphSm(pid)}
        <span class="log-model" title="${escapeHtml(r.model)}">${escapeHtml(r.model)}</span>
        <span class="log-num">${fmtTokens(r.total_tokens)} tok</span>
        <span class="log-num">${fmtLatency(r.elapsed_ms)}</span>
        ${badge}
      </div>`;
    }
    return `<div class="log-row">
      <span class="log-time">${fmtClock(r.ts)}</span>
      ${glyphSm(pid)}
      <span class="log-model" title="${escapeHtml(r.model)}">${escapeHtml(r.model)}</span>
      <span class="log-account" title="${escapeHtml(r.account)}">${escapeHtml(acctLabelByKey(r.account))}</span>
      <span class="log-num">${fmtTokens(r.total_tokens)} tok</span>
      <span class="log-num">${fmtLatency(r.elapsed_ms)}</span>
      ${badge}
    </div>`;
  }

  // ───────── 渲染：账号 ─────────

  function renderAccounts() {
    const body = $('#accountsBody');
    if (!state.status) { setHtml(body, loadingCard('正在读取账号…')); return; }
    let html = rotationPanelHtml();
    html += visibleProviders().map((p) => providerAccountsHtml(p)).join('');
    setHtml(body, html);
  }

  function rotationPanelHtml() {
    const rot = state.rotation || (state.status && state.status.rotation) || {};
    const options = (state.rotation && state.rotation.options) || [
      { value: 'balanced', label: '负载均衡' },
      { value: 'credit', label: '额度优先' },
      { value: 'roundrobin', label: '轮询' },
    ];
    // 后端选项标签带着解释，放进分段控件太长；这里用短标签，解释在下面一行。
    const SHORT = { balanced: '负载均衡', credit: '额度优先', roundrobin: '轮转' };
    const current = rot.strategy || 'balanced';
    const minCredit = Number(rot.min_credit) > 0 ? '低于 ' + rot.min_credit + ' credit 的账号不参与选号。' : '';
    const hint = current === 'roundrobin'
      ? '轮转：每次请求按账号顺序轮换，流量平均分摊到每家上游。'
      : current === 'credit'
        ? '额度优先：剩余 credit 最多的账号先上。' + minCredit
        : '负载均衡：并发最少、冷却已过的账号先上。' + minCredit;
    return `<section class="panel">
      <div class="panel-head"><div class="panel-title">选号策略</div></div>
      <div class="panel-body">
        <div class="segmented">${options.map((o) =>
          `<button class="mx-btn${o.value === current ? ' active' : ''}" data-strategy="${escapeHtml(o.value)}">${escapeHtml(SHORT[o.value] || o.label)}</button>`).join('')}</div>
        <p class="mx-helper">${escapeHtml(hint)}</p>
      </div>
    </section>`;
  }

  function providerAccountsHtml(p) {
    const accounts = accountsOf(p.id);
    const enabled = accounts.filter((a) => a.enabled).length;
    const load = providerLoad(p.id);
    const meta = `<span><b>${enabled}</b> / ${accounts.length} 启用</span>
      <span><b>${modelsOf(p.id).length}</b> 模型</span>
      <span>负载 <b>${load.inFlight}</b> / ${load.limit || '—'}</span>`;

    const sites = p.sites || [];
    const busy = state.syncBusy[p.id];
    const picked = state.sitePick[p.id] || '';
    const actions = (sites.length > 1
      ? `<div class="mx-input-wrap site-select"><select class="mx-input" data-site-for="${p.id}" aria-label="站点">${sites.map((s) =>
        `<option value="${escapeHtml(s.value)}"${s.value === picked ? ' selected' : ''}>${escapeHtml(s.label)}</option>`).join('')}</select></div>`
      : '')
      + (p.oauth ? `<button class="mx-btn mx-btn-sm mx-btn-primary" data-login="${p.id}">登录</button>` : '')
      + `<button class="mx-btn mx-btn-sm mx-btn-secondary" data-add="${p.id}">${p.auth === 'aksk' ? '添加 AK/SK' : '添加 Token'}</button>`
      + (accounts.length ? `<button class="mx-btn mx-btn-sm mx-btn-ghost" data-sync="${p.id}"${busy ? ' disabled' : ''}>${busy ? '同步中…' : '同步模型'}</button>` : '');

    // 未接入时面板头已经给了「登录 / 添加」，空状态里不再重复同一组按钮。
    const body = accounts.length
      ? `<div class="acct-grid">${accounts.map(accountCardHtml).join('')}</div>`
      : `<div class="empty"><b>还没有接入 ${escapeHtml(p.label)}</b><span>用面板右上角的「登录」或「${p.auth === 'aksk' ? '添加 AK/SK' : '添加 Token'}」接入，同步模型后即可在客户端调用。</span></div>`;
    return psec(p, meta, actions, body, { flush: !accounts.length });
  }

  function credentialHtml(a) {
    const p = prov(a.provider);
    const parts = [];
    if (p.auth === 'aksk') {
      const id = oauthIdentity(a.id);
      if (a.oauth || id || !a.ak || a.ak === '****') {
        parts.push('<span class="mx-badge mx-badge-neutral">OAuth</span>');
        if (!id) parts.push('<span>凭证缺失，需要重新登录</span>');
        else if (Number(id.remaining_secs) <= 0) parts.push(`<span class="acct-warn">凭证已过期，需要重新登录</span>`);
        else parts.push(`<span>凭证剩 ${fmtDuration(id.remaining_secs * 1000)}</span>`);
        return parts.join('');
      }
      parts.push('<span class="mx-badge mx-badge-neutral">AK/SK</span>');
      parts.push(`<span class="mono">${escapeHtml(a.ak)}</span>`);
      return parts.join('');
    }
    parts.push('<span class="mx-badge mx-badge-neutral">Token</span>');
    const site = siteLabel(a.provider, a.site);
    if (site && site !== '默认') parts.push(`<span>${escapeHtml(site)}</span>`);
    if (a.auto_refresh) parts.push('<span>自动续期</span>');
    if (a.token_expires_at) parts.push(`<span>${fmtUntil(a.token_expires_at)}</span>`);
    return parts.join('');
  }

  function healthHtml(a) {
    const h = healthOf(a.id);
    if (!a.enabled) return '<span class="mx-badge mx-badge-neutral">已停用</span>';
    if (h && h.cooldown_remaining > 0) return `<span class="mx-badge mx-badge-error">冷却 ${Math.ceil(h.cooldown_remaining)} 秒</span>`;
    // OAuth 凭证过期后账号虽然还是 enabled，实际请求必然失败。
    const id = oauthIdentity(a.id);
    if (a.oauth && (!id || Number(id.remaining_secs) <= 0)) {
      return '<span class="mx-badge mx-badge-warning">凭证过期</span>';
    }
    if (!h) return '<span class="mx-badge mx-badge-neutral">未知</span>';
    if (h.consecutive_failures > 0) return `<span class="mx-badge mx-badge-warning">连续失败 ${h.consecutive_failures}</span>`;
    return '<span class="mx-badge mx-badge-success">正常</span>';
  }

  function accountCardHtml(a) {
    const h = healthOf(a.id) || {};
    const r = rotationOf(a.id);
    const limit = h.limit || 0;
    const inFlight = h.in_flight || 0;
    const load = limit ? Math.min(100, Math.round((inFlight / limit) * 100)) : 0;
    const probe = state.probes[a.id];
    const id = escapeHtml(a.id);
    const id0 = oauthIdentity(a.id);
    const stale = a.enabled && a.oauth && (!id0 || Number(id0.remaining_secs) <= 0);
    return `<div class="acct${a.enabled ? '' : ' is-off'}${h.cooldown_remaining > 0 ? ' is-cooling' : ''}${stale ? ' is-stale' : ''}">
      <div class="acct-top">
        <span class="acct-name" title="${id}">${escapeHtml(acctLabel(a))} <span class="acct-id">${escapeHtml(acctShort(a.id))}</span></span>
        ${healthHtml(a)}
      </div>
      <div class="acct-tags">${credentialHtml(a)}</div>
      <div class="acct-nums">
        <div class="acct-num"><b>${inFlight} / ${limit || '—'}</b><span>在途 / 上限</span></div>
        <div class="acct-num"><b>${a.model_count || 0}</b><span>模型</span></div>
        <div class="acct-num"><b>${fmtIdle(r && r.idle_ms)}</b><span>最近使用</span></div>
      </div>
      <div class="meter${load >= 80 ? ' warn' : ''}"><i style="width:${load}%"></i></div>
      <div class="acct-probe${probe ? (probe.ok ? ' ok' : ' fail') : ''}">${probe ? escapeHtml(probe.text) : ''}</div>
      <div class="acct-foot">
        <label class="mx-switch" title="启用 / 停用">
          <input type="checkbox" data-toggle="${id}"${a.enabled ? ' checked' : ''} aria-label="启用 ${id}">
          <span class="mx-switch-track"><span class="mx-switch-thumb"></span></span>
        </label>
        <div class="row-actions">
          <button class="mx-btn mx-btn-sm mx-btn-ghost" data-probe="${id}"${probe && probe.loading ? ' disabled' : ''}>${probe && probe.loading ? '检测中…' : '检测'}</button>
          <button class="mx-btn mx-btn-sm mx-btn-ghost" data-edit="${id}">编辑</button>
          <button class="icon-btn danger" data-del="${id}" title="删除账号" aria-label="删除账号 ${id}">${ICON.trash}</button>
        </div>
      </div>
    </div>`;
  }

  // ───────── 渲染：模型 ─────────

  function renderModels() {
    const box = $('#modelSections');
    if (!state.status) { setHtml(box, loadingCard('正在读取模型…')); return; }
    const q = state.modelQuery.trim().toLowerCase();
    const providers = visibleProviders().filter((p) => {
      if (!q) return true;
      return modelsOf(p.id).some((m) => m.id.toLowerCase().includes(q));
    });
    let html = '';
    providers.forEach((p) => {
      const all = modelsOf(p.id);
      const list = all.filter((m) => {
        if (state.modelChannel === 'benefit' && m.channel !== 'benefit') return false;
        if (state.modelChannel === 'package' && m.channel === 'benefit') return false;
        return !q || m.id.toLowerCase().includes(q);
      });
      if (!list.length) return;
      const busy = state.syncBusy[p.id];
      const meta = `<span><b>${list.length}</b> 个${list.length !== all.length ? '，共 ' + all.length + ' 个' : ''}</span>`;
      const actions = `<button class="mx-btn mx-btn-sm mx-btn-ghost" data-sync="${p.id}"${busy ? ' disabled' : ''}>${busy ? '同步中…' : '同步模型'}</button>`;
      html += psec(p, meta, actions, list.map(modelRowHtml).join(''), { flush: true });
    });
    if (!html) {
      html = q || state.modelChannel !== 'all'
        ? '<div class="panel"><div class="panel-body"><div class="empty">没有匹配的模型，换个关键词或筛选条件试试。</div></div></div>'
        : '<div class="panel"><div class="panel-body"><div class="empty">还没有模型。先到「账号」页接入一家上游，再点「同步模型」。</div></div></div>';
    }
    setHtml(box, html);
    renderPicker();
    renderTestPanel();
  }

  function modelRowHtml(m) {
    const owners = ownerIndex().get(m.id) || [];
    const meta = [];
    if (m.context_window) meta.push(fmtContext(m.context_window) + ' 上下文');
    if (m.max_tokens) meta.push('输出 ' + fmtContext(m.max_tokens));
    return `<div class="mrow">
      <div class="mrow-main">
        <span class="mrow-id">${escapeHtml(m.id)}</span>
        <span class="mx-badge mx-badge-${m.channel === 'benefit' ? 'success' : 'neutral'}">${m.channel === 'benefit' ? '免费' : '套餐'}</span>
        ${meta.length ? `<span class="mrow-meta">${escapeHtml(meta.join(' · '))}</span>` : ''}
      </div>
      <div class="mrow-owners"><span class="owners" title="${escapeHtml(owners.join('、'))}">${owners.length ? owners.length + ' 个账号' : '无账号'}</span></div>
      <div class="mrow-actions">
        ${copyBtn(m.id, '复制模型名')}
        <button class="mx-btn mx-btn-sm mx-btn-ghost" data-try="${escapeHtml(m.id)}">测试</button>
      </div>
    </div>`;
  }

  let ownerCache = null;
  function ownerIndex() {
    if (ownerCache) return ownerCache;
    ownerCache = new Map();
    ((state.status && state.status.accounts) || []).forEach((a) => {
      (a.models || []).forEach((id) => {
        if (!ownerCache.has(id)) ownerCache.set(id, []);
        ownerCache.get(id).push(a.id);
      });
    });
    return ownerCache;
  }

  function renderPicker() {
    const btn = $('#modelPickerBtn');
    const value = $('#modelPickerValue');
    const badge = $('#testBadge');
    const pop = $('#modelPickerPop');
    if (!btn) return;
    const selected = state.selectedModel;
    value.textContent = selected || '选择模型';
    value.classList.toggle('placeholder', !selected);
    if (badge) {
      badge.textContent = selected ? '已选择' : '未选择';
      badge.className = 'mx-badge ' + (selected ? 'mx-badge-success' : 'mx-badge-neutral');
    }
    const open = !pop.hidden;
    btn.setAttribute('aria-expanded', open ? 'true' : 'false');
    $('#modelPicker').classList.toggle('open', open);
    if (!open) return;

    const q = ($('#modelPickerSearch').value || '').trim().toLowerCase();
    let html = '';
    visibleProviders().forEach((p) => {
      const list = modelsOf(p.id).filter((m) => !q || m.id.toLowerCase().includes(q));
      if (!list.length) return;
      html += `<div class="picker-group">${glyphSm(p.id)}<span>${escapeHtml(p.label)}</span></div>`;
      html += list.map((m) => `<div class="picker-item${m.id === selected ? ' selected' : ''}" role="option" aria-selected="${m.id === selected}" data-model="${escapeHtml(m.id)}">
        <span>${escapeHtml(m.id)}</span><small>${m.channel === 'benefit' ? '免费' : '套餐'}</small>
      </div>`).join('');
    });
    setHtml($('#modelPickerList'), html || '<div class="picker-empty">没有匹配的模型</div>');
  }

  function openPicker() {
    const pop = $('#modelPickerPop');
    if (!pop.hidden) return;
    pop.hidden = false;
    const search = $('#modelPickerSearch');
    search.value = '';
    renderPicker();
    search.focus();
  }

  function closePicker() {
    const pop = $('#modelPickerPop');
    if (pop.hidden) return;
    pop.hidden = true;
    renderPicker();
  }

  function selectModel(id, focusPanel) {
    state.selectedModel = id;
    state.testResult = null;
    // 直接收起并重绘：closePicker 在已收起时不重绘，按钮上的模型名会停在旧值。
    $('#modelPickerPop').hidden = true;
    renderPicker();
    renderTestPanel();
    if (focusPanel && window.innerWidth < 1240) {
      const panel = $('#testPanel');
      if (panel) panel.scrollIntoView({ behavior: 'smooth', block: 'start' });
    }
  }

  function renderTestPanel() {
    const btn = $('#runTestBtn');
    const meta = $('#testMeta');
    const out = $('#testOutput');
    if (!btn) return;
    btn.disabled = state.testing;
    btn.textContent = state.testing ? '请求中…' : '发送测试';
    const r = state.testResult;
    if (meta) meta.textContent = state.testing ? '真实请求会消耗一次上游额度' : '';
    if (!r) { out.hidden = true; setHtml(out, ''); return; }
    out.hidden = false;
    const usage = r.usage || {};
    const parts = [
      `<div class="test-status"><span class="mx-badge mx-badge-${r.ok ? 'success' : 'error'}">${r.ok ? '成功' : '失败'}</span>`
      + (r.status ? `<span>HTTP ${r.status}</span>` : '')
      + (r.elapsed_ms != null ? `<span>耗时 ${fmtLatency(r.elapsed_ms)}</span>` : '')
      + `<span class="mono">${escapeHtml(state.selectedModel)}</span></div>`,
    ];
    if (r.reasoning) {
      parts.push(`<details class="test-reasoning"><summary>思维链</summary><div class="test-content">${escapeHtml(r.reasoning)}</div></details>`);
    }
    if (r.content) parts.push(`<div class="test-content">${escapeHtml(r.content)}</div>`);
    if (r.error) {
      const err = typeof r.error === 'string' ? r.error : JSON.stringify(r.error);
      parts.push(`<div class="test-content mono">${escapeHtml(err)}</div>`);
    }
    if (usage.total_tokens != null) {
      parts.push(`<div class="test-usage"><span>输入 ${fmtExact(usage.prompt_tokens)}</span><span>输出 ${fmtExact(usage.completion_tokens)}</span><span>合计 ${fmtExact(usage.total_tokens)}</span></div>`);
    }
    setHtml(out, `<div class="test-result">${parts.join('')}</div>`);
  }

  // ───────── 渲染：用量 ─────────

  function renderUsage() {
    const body = $('#usageBody');
    const u = state.usage;
    const meta = $('#usageMeta');
    $$('#usageRange [data-hours]').forEach((b) => b.classList.toggle('active', Number(b.dataset.hours) === state.usageHours));
    if (!u) { setHtml(body, loadingCard('正在读取用量…')); return; }

    const s = u.summary || {};
    const req = s.requests || 0;
    const failed = s.failed_requests || 0;
    const rate = req ? Math.round(((req - failed) / req) * 100) : 100;
    const hoursLabel = state.usageHours <= 1 ? '最近 1 小时' : state.usageHours <= 24 ? '最近 24 小时' : state.usageHours <= 168 ? '最近 7 天' : '最近 30 天';
    if (meta) meta.textContent = hoursLabel + ' · 本地保留 ' + fmtExact(u.retained || 0) + ' 条记录';

    let html = `<div class="kpis">
      ${kpi('请求数', fmtExact(req), hoursLabel)}
      ${kpi('Tokens', fmtTokens(s.total_tokens), fmtExact(s.total_tokens))}
      ${kpi('平均耗时', req ? fmtLatency(s.avg_elapsed_ms) : '—', '含上游排队')}
      ${kpi('成功率', req ? rate + '%' : '—', '失败 ' + fmtExact(failed) + ' 次')}
    </div>`;

    html += usageChartHtml(u);
    html += usageProviderHtml(u);
    html += usageTabsHtml(u);
    setHtml(body, html);
  }

  function usageChartHtml(u) {
    const series = u.series || [];
    const daily = u.bucket === 'day';
    const order = state.providers.map((p) => p.id);
    const max = series.reduce((m, b) => Math.max(m, Number(b.total_tokens) || 0), 0);
    const cols = series.map((b) => {
      const d = new Date(b.ts * 1000);
      const label = daily
        ? (d.getMonth() + 1) + '/' + d.getDate()
        : String(d.getHours()).padStart(2, '0') + ':00';
      const title = daily
        ? (d.getMonth() + 1) + ' 月 ' + d.getDate() + ' 日'
        : (d.getMonth() + 1) + '/' + d.getDate() + ' ' + label;
      const split = b.providers || {};
      const total = Number(b.total_tokens) || 0;
      let segs = '';
      const tip = [title];
      order.forEach((pid) => {
        const v = Number((split[pid] && split[pid].total_tokens) || 0);
        if (!v) return;
        segs += `<div class="seg p-${pid}" style="height:${Math.max(1.5, (v / max) * 100)}%"></div>`;
        tip.push((SHORT[pid] || pid) + ' ' + fmtExact(v));
      });
      if (!total && b.requests) segs = '<div class="seg" style="height:2px;background:var(--mx-t3);"></div>';
      tip.push('合计 ' + fmtExact(total) + ' tokens · ' + fmtExact(b.requests || 0) + ' 次请求');
      return `<div class="col" data-tip="${escapeHtml(tip.join('\n'))}">${segs}</div>`;
    }).join('');
    const xaxis = series.map((b) => {
      const d = new Date(b.ts * 1000);
      const label = daily
        ? (d.getMonth() + 1) + '/' + d.getDate()
        : String(d.getHours()).padStart(2, '0');
      // 柱太多时只保留间隔标签，避免刻度糊成一片
      const dense = series.length > 18;
      const show = !dense || (series.indexOf(b) % Math.ceil(series.length / 12) === 0);
      return `<span>${show ? label : ''}</span>`;
    }).join('');
    const legend = state.providers.map((p) => {
      const row = (u.by_provider || []).find((x) => x.provider === p.id);
      return `<span class="p-${p.id}"><i></i>${escapeHtml(SHORT[p.id] || p.label)} ${row ? fmtTokens(row.total_tokens) : '0'}</span>`;
    }).join('');
    return `<section class="panel">
      <div class="panel-head">
        <div class="panel-title">Token 趋势</div>
        <div class="panel-meta">${daily ? '按天' : '按小时'} · 悬停看明细</div>
      </div>
      <div class="panel-body">
        ${series.length
          ? `<div class="chart-plot"><div class="chart-scroll"><div class="chart">${cols}</div></div></div><div class="chart-scroll"><div class="chart-x">${xaxis}</div></div>`
          : '<div class="chart-empty">所选时间范围内还没有请求</div>'}
        <div class="legend">${legend}</div>
      </div>
    </section>`;
  }

  function usageProviderHtml(u) {
    const rows = (u.by_provider || []).filter((r) => state.providerFilter === 'all' || r.provider === state.providerFilter);
    const total = rows.reduce((n, r) => n + (r.total_tokens || 0), 0) || 1;
    if (!rows.length) return '';
    return `<section class="panel">
      <div class="panel-head"><div class="panel-title">按提供商</div></div>
      <div class="panel-body flush">
        <table class="mx-table">
          <thead><tr><th>提供商</th><th>请求</th><th>Tokens</th><th>占比</th><th>平均耗时</th><th>失败</th></tr></thead>
          <tbody>${rows.map((r) => {
            const p = prov(r.provider);
            const share = Math.round(((r.total_tokens || 0) / total) * 100);
            return `<tr class="p-${p.id}">
              <td data-label="提供商"><span style="display:inline-flex;align-items:center;gap:8px">${glyphSm(p.id)}${escapeHtml(p.label)}</span></td>
              <td data-label="请求">${fmtExact(r.requests)}</td>
              <td data-label="Tokens">${fmtTokens(r.total_tokens)}</td>
              <td data-label="占比"><span style="display:flex;align-items:center;gap:8px"><span class="meter" style="flex:1;min-width:60px"><i style="width:${share}%"></i></span><span class="mono">${share}%</span></span></td>
              <td data-label="平均耗时">${fmtLatency(r.avg_elapsed_ms)}</td>
              <td data-label="失败">${fmtExact(r.failed_requests)}</td>
            </tr>`;
          }).join('')}</tbody>
        </table>
      </div>
    </section>`;
  }

  // 账号列显示上游用户名，取不到再退回截断的 id。
  function acctLabelByKey(id) {
    const acc = ((state.status && state.status.accounts) || []).find((a) => a.id === id);
    return acc ? acctLabel(acc) : acctShort(id);
  }

  function usageTabsHtml(u) {
    const views = [['model', '按模型'], ['account', '按账号'], ['recent', '最近请求']];
    const tabs = `<div class="segmented spacer">${views.map(([v, label]) =>
      `<button class="mx-btn${state.usageView === v ? ' active' : ''}" data-usage-view="${v}">${label}</button>`).join('')}</div>`;

    let html = `<section class="panel">
      <div class="panel-head"><div class="panel-title">明细</div><div class="panel-tools">${tabs}</div></div>
      <div class="panel-body flush">`;

    if (state.usageView === 'recent') {
      const records = (state.recent && state.recent.records) || [];
      return html + (records.length ? records.slice(0, 60).map(feedRowHtml).join('') : '<div class="empty">所选时间范围内没有请求</div>') + '</div></section>';
    }

    const key = state.usageView === 'model' ? 'by_model' : 'by_account';
    const field = state.usageView === 'model' ? 'model' : 'account';
    const accountProvider = new Map(((state.status && state.status.accounts) || []).map((a) => [a.id, a.provider]));
    const groups = new Map();
    (u[key] || []).forEach((row) => {
      const pid = field === 'model' ? providerOfModel(row.model) : accountProvider.get(row.account) || 'codearts';
      if (state.providerFilter !== 'all' && pid !== state.providerFilter) return;
      if (!groups.has(pid)) groups.set(pid, []);
      groups.get(pid).push(row);
    });
    if (!groups.size) return html + '<div class="empty">所选时间范围内没有请求</div></div></section>';

    visibleProviders().forEach((p) => {
      const rows = groups.get(p.id);
      if (!rows || !rows.length) return;
      html += `<div class="pool-group-head">${glyphSm(p.id)}<span><b>${escapeHtml(SHORT[p.id] || p.label)}</b> · ${rows.length} 个${field === 'model' ? '模型' : '账号'}</span></div>`;
      html += `<table class="mx-table">
        <thead><tr><th>${field === 'model' ? '模型' : '账号'}</th><th>请求</th><th>Tokens</th><th>平均耗时</th><th>失败</th></tr></thead>
        <tbody>${rows.map((r) => `<tr>
          <td data-label="${field === 'model' ? '模型' : '账号'}"><span class="mono">${escapeHtml(field === 'model' ? r[field] : acctLabelByKey(r[field]))}</span></td>
          <td data-label="请求">${fmtExact(r.requests)}</td>
          <td data-label="Tokens">${fmtTokens(r.total_tokens)}</td>
          <td data-label="平均耗时">${fmtLatency(r.avg_elapsed_ms)}</td>
          <td data-label="失败">${fmtExact(r.failed_requests)}</td>
        </tr>`).join('')}</tbody>
      </table>`;
    });
    return html + '</div></section>';
  }

  // ───────── 渲染：华为云额度与签到 ─────────

  function renderHuawei() {
    $$('#huaweiTabs [data-tab]').forEach((b) => b.classList.toggle('active', b.dataset.tab === state.tab));
    if (state.tab === 'checkin') renderCheckin();
    else renderQuota();
  }

  function renderQuota() {
    const body = $('#huaweiBody');
    const data = state.quota;
    if (!data) { setHtml(body, loadingCard('正在读取额度，首次读取会向上游拉取…')); return; }
    const accounts = data.accounts || [];
    const ok = accounts.filter((a) => a.ok);
    const sum = (k) => ok.reduce((n, a) => n + (Number(a[k]) || 0), 0);
    const p = prov('codearts');

    let html = `<div class="kpis">
      ${kpi('总额度', fmtCredit(sum('total_amount')), ok.length + ' 个账号')}
      ${kpi('剩余', fmtCredit(sum('total_remain')), 'credit')}
      ${kpi('已用', fmtCredit(sum('total_used')), 'credit')}
      ${kpi('累计 tokens', fmtTokens(sum('used_tokens')), fmtExact(sum('used_tokens')))}
    </div>`;

    const meta = `<span><b>${ok.length}</b> / ${accounts.length} 读取成功</span>`;
    const actions = '<button class="mx-btn mx-btn-sm mx-btn-secondary" id="refreshQuotaBtn">刷新额度</button>';
    const cards = accounts.length ? `<div class="qgrid">${accounts.map(quotaCardHtml).join('')}</div>` : '';
    const empty = accounts.length ? '' : '<div class="empty">还没有 CodeArts 账号。到「账号」页登录或添加 AK/SK 后再回来。</div>';
    html += psec(p, meta, actions, cards + empty, { flush: !accounts.length });

    const links = data.links || [];
    if (links.length) {
      html += `<section class="panel">
        <div class="panel-head"><div class="panel-title">官方入口</div></div>
        <div class="panel-body flush">${links.map((l) => `<div class="link-row">
          <div class="link-main"><a class="link-title" href="${escapeHtml(l.url)}" target="_blank" rel="noopener noreferrer">${escapeHtml(l.name)}</a><span class="link-desc">${escapeHtml(l.desc || '')}</span></div>
          ${copyBtn(l.url, '复制链接')}
        </div>`).join('')}</div>
      </section>`;
    }
    setHtml(body, html);
  }

  function quotaCardHtml(a) {
    if (!a.ok) {
      return `<div class="qcard">
        <div class="qcard-head"><span class="qcard-name" title="${escapeHtml(a.id)}">${escapeHtml(acctShort(a.id))}</span><span class="mx-badge mx-badge-error">获取失败</span></div>
        <p class="mx-helper" style="margin-top:8px">${escapeHtml(a.error || '未知错误')}</p>
      </div>`;
    }
    const amount = Number(a.total_amount) || 0;
    const remain = Number(a.total_remain) || 0;
    const ratio = amount ? Math.max(0, Math.min(100, (remain / amount) * 100)) : 0;
    const level = ratio < 10 ? ' bad' : ratio < 30 ? ' warn' : '';
    const pkgs = (a.packages || []).map((pk) => {
      const pa = Number(pk.amount) || 0;
      const pr = Number(pk.remain) || 0;
      const pratio = pa ? Math.max(0, Math.min(100, (pr / pa) * 100)) : 0;
      return `<div class="pkg-row"><span class="pkg-name" title="${escapeHtml(pk.name)}">${escapeHtml(pk.name)}</span>
        <span>${fmtCredit(pr)} / ${fmtCredit(pa)}</span><span>${Math.round(pratio)}%</span>
        <span class="meter"><i style="width:${pratio}%"></i></span></div>`;
    }).join('');
    return `<div class="qcard">
      <div class="qcard-head">
        <span class="qcard-name" title="${escapeHtml(a.id)}">${escapeHtml(acctShort(a.id))}</span>
        <span class="mx-badge mx-badge-success">已获取</span>
      </div>
      <div class="qcard-nums">剩余 <strong>${fmtCredit(remain)}</strong> / ${fmtCredit(amount)} · 已用 ${fmtCredit(a.total_used)} · 累计 tokens ${fmtExact(a.used_tokens)}</div>
      <div class="meter${level}"><i style="width:${ratio}%"></i></div>
      ${pkgs ? `<div class="pkg-list">${pkgs}</div>` : ''}
    </div>`;
  }

  // 后端把上游活动状态归一成 CLAIMED / CONFIRMED / CONSUME / CONSUMED；
  // 老版本前端只认 COMPLETED，导致已领取的活动直接露出英文原文。
  function activityStatus(act) {
    const raw = String(act && act.status || '').toUpperCase();
    if (['CLAIMED', 'CONFIRMED', 'CONSUME', 'CONSUMED'].includes(raw)) return { tone: 'success', text: '已领取' };
    if (act && act.claimable) return { tone: 'warning', text: '可领取' };
    if (!raw) return { tone: 'neutral', text: '未开始' };
    return { tone: 'neutral', text: '不可领取' };
  }

  // 活动明细走 serde 的 camelCase（benefitAmount），外层账号信息仍是 snake_case。
  function actAmount(act) {
    const v = act && (act.benefitAmount != null ? act.benefitAmount : act.benefit_amount);
    return Number(v) || 0;
  }

  function activityKind(kind) {
    const k = String(kind || '').toUpperCase();
    if (k === 'USER_LOGIN' || k === 'DAILY_CLAIM') return '每日签到';
    if (k.includes('STUDENT')) return '学生认证';
    if (k.includes('INVITE')) return '邀请';
    return kind || '—';
  }

  function renderCheckin() {
    const body = $('#huaweiBody');
    const data = state.checkin;
    if (!data) { setHtml(body, loadingCard('正在读取签到状态…')); return; }
    const p = prov('codearts');
    const accounts = data.accounts || [];
    const done = Number(data.completed_count) || 0;
    const claimed = accounts.length > 0 && done === accounts.length;
    const hero = `<div class="callout">
      <span class="mx-badge mx-badge-${accounts.length === 0 ? 'neutral' : claimed ? 'success' : 'warning'}">${accounts.length === 0 ? '无账号' : claimed ? '今日已签到' : '待签到'}</span>
      <div class="callout-text">${accounts.length === 0
        ? '还没有启用中的 CodeArts 账号；签到只作用于华为云 CodeArts 账号。'
        : claimed
          ? `全部 ${accounts.length} 个账号今日已签到，明日 01:00 自动继续。`
          : `已完成 ${done} / ${accounts.length} 个账号。每日 01:00 自动签到，也可以现在手动触发。`}</div>
      <button class="mx-btn mx-btn-primary" id="runCheckinBtn"${accounts.length && !claimed ? '' : ' disabled'}>${claimed ? '今日已完成' : '立即签到'}</button>
    </div>`;

    const cards = accounts.map((a) => {
      const badge = a.ok
        ? `<span class="mx-badge mx-badge-${a.claimed_today ? 'success' : 'info'}">${a.claimed_today ? '已到账' : '待领取'}</span>`
        : '<span class="mx-badge mx-badge-error">查询失败</span>';
      const rows = (a.activities || []).map((act) => {
        const st = activityStatus(act);
        return `<tr>
          <td data-label="活动">${escapeHtml(act.title || '—')}</td>
          <td data-label="类型">${escapeHtml(activityKind(act.type || act.kind))}</td>
          <td data-label="积分">${actAmount(act) ? '+' + escapeHtml(actAmount(act)) : '—'}</td>
          <td data-label="状态"><span class="mx-badge mx-badge-${st.tone}">${escapeHtml(st.text)}</span></td>
        </tr>`;
      }).join('');
      const table = rows ? `<table class="mx-table"><thead><tr><th>活动</th><th>类型</th><th>积分</th><th>状态</th></tr></thead><tbody>${rows}</tbody></table>`
        : `<p class="mx-helper" style="padding:12px 14px">${escapeHtml(a.message || '没有可领取的活动')}</p>`;
      return `<div class="panel" style="margin-bottom:10px">
        <div class="panel-head"><div class="panel-title mono">${escapeHtml(String(a.account).slice(0, 12))}</div><div class="panel-tools">${badge}</div></div>
        <div class="panel-body flush">${table}</div>
      </div>`;
    }).join('');

    const meta = `<span><b>${done}</b> / ${accounts.length} 已完成</span>`;
    const empty = accounts.length ? '' : '<div class="empty">没有可签到的账号。</div>';
    let html = hero + psec(p, meta, '', cards + empty, { flush: !accounts.length });

    const last = (state.checkinLast && state.checkinLast.accounts) || [];
    if (last.length) {
      const lines = last.slice(0, 5).map((r) => {
        const o = r.outcome || {};
        return fmtDateTime(o.at) + '  ' + r.account + '  ' + (r.trigger === 'auto' ? '自动' : '手动') + '  ' + (o.message || '');
      }).join('\n');
      html += `<section class="panel"><div class="panel-head"><div class="panel-title">最近签到</div></div>
        <div class="panel-body"><p class="mx-helper" style="margin:0;white-space:pre-line;font-family:var(--mx-mono);font-size:11.5px">${escapeHtml(lines)}</p></div></section>`;
    }

    html += `<section class="panel"><div class="panel-head"><div class="panel-title">说明</div></div>
      <div class="panel-body"><ul class="notes">
        <li>本功能通过华为云控制台活动接口实现，使用账号 AK/SK 鉴权；OAuth 账号会先换取临时 AK/SK。</li>
        <li>每 5 分钟自动轮询一次签到状态；每日 01:00 自动执行签到。</li>
        <li>签到领取的是 CodeArts 套餐 credit，与套餐额度叠加。</li>
      </ul></div></section>`;
    setHtml(body, html);
  }

  // ───────── 渲染：客户端接入 ─────────

  function connModel() {
    const sel = $('#connModel');
    return sel && sel.value ? sel.value : 'deepseek-v4.1-flash';
  }

  function renderConnect() {
    const s = state.status;
    const listen = (s && s.summary && s.summary.listen) || '127.0.0.1:8787';
    const base = 'http://' + listen + '/v1';
    const key = $('#connKey').textContent.trim() || 'codearts';
    const baseEl = $('#connBase');
    if (baseEl) baseEl.textContent = base;

    // 示例模型：按提供商分组
    const sel = $('#connModel');
    if (sel) {
      const prev = sel.value;
      let html = '';
      state.providers.forEach((p) => {
        const list = modelsOf(p.id);
        if (!list.length) return;
        html += `<optgroup label="${escapeHtml(p.label)}">${list.map((m) =>
          `<option value="${escapeHtml(m.id)}">${escapeHtml(m.id)}</option>`).join('')}</optgroup>`;
      });
      setHtml(sel, html || '<option value="deepseek-v4.1-flash">deepseek-v4.1-flash</option>');
      if (prev && $$('option', sel).some((o) => o.value === prev)) sel.value = prev;
    }

    const model = connModel();
    const snippets = {
      curl: `curl ${base}/chat/completions \\\n  -H "Content-Type: application/json" \\\n  -H "Authorization: Bearer ${key}" \\\n  -d '{\n    "model": "${model}",\n    "messages": [{"role": "user", "content": "你好"}],\n    "stream": true\n  }'`,
      python: `from openai import OpenAI\n\nclient = OpenAI(\n    base_url="${base}",\n    api_key="${key}",\n)\n\nresp = client.chat.completions.create(\n    model="${model}",\n    messages=[{"role": "user", "content": "你好"}],\n)\nprint(resp.choices[0].message.content)`,
      env: `OPENAI_BASE_URL=${base}\nOPENAI_API_KEY=${key}\nOPENAI_MODEL=${model}`,
    };
    const code = $('#snippetCode');
    if (code) code.textContent = snippets[state.snippet] || snippets.curl;
    $$('#snippetTabs [data-snippet]').forEach((b) => b.classList.toggle('active', b.dataset.snippet === state.snippet));
  }

  // ───────── 渲染：汇总 ─────────

  function renderRoute() {
    switch (state.route) {
      case 'overview': renderOverview(); break;
      case 'accounts': renderAccounts(); break;
      case 'models': renderModels(); break;
      case 'usage': renderUsage(); break;
      case 'huawei': renderHuawei(); break;
      case 'connect': renderConnect(); break;
      default: break;
    }
  }

  function renderAll() {
    renderChrome();
    if (state.mutating > 0) return; // 有写操作在途：先不重绘，避免把用户刚点的开关刷回去
    ownerCache = null;
    renderRoute();
  }

  // ───────── 动作：账号 ─────────

  function fillProviderSelect() {
    const sel = $('#fProvider');
    sel.innerHTML = state.providers.map((p) => `<option value="${p.id}">${escapeHtml(p.label)}</option>`).join('');
  }

  function fillSiteSelect(pid) {
    const p = prov(pid);
    const sites = p.sites || [];
    $('#siteField').hidden = !sites.length;
    $('#fSite').innerHTML = sites.map((s) => `<option value="${escapeHtml(s.value)}">${escapeHtml(s.label)}</option>`).join('');
  }

  function syncAccountFields() {
    const p = prov($('#fProvider').value);
    const codearts = p.auth === 'aksk';
    $('#codeartsFields').hidden = !codearts;
    $('#tokenFields').hidden = codearts;
    fillSiteSelect(p.id);
    if (!state.editing) $('#accountModalTitle').textContent = '添加账号 · ' + p.label;
    $('#providerHint').textContent = codearts
      ? '华为云 CodeArts 用 AK/SK 鉴权，也可以直接点分区上的「登录」走 OAuth。'
      : '用 ' + p.label + ' 登录后的 access token 添加；也可以点分区上的「登录」自动获取。';
  }

  function openAccountModal(provider, account) {
    state.editing = account ? account.id : null;
    fillProviderSelect();
    const p = prov(account ? account.provider : provider || 'codearts');
    $('#fProvider').value = p.id;
    $('#fProvider').disabled = !!account;
    $('#accountModalTitle').textContent = account ? '编辑账号 ' + acctLabel(account) : '添加账号 · ' + p.label;
    $('#fId').value = account ? account.id : '';
    $('#fId').disabled = !!account;
    $('#fId').placeholder = account ? '' : '留空自动生成，例如 main、backup';
    $('#fAk').value = '';
    $('#fSk').value = '';
    $('#fToken').value = '';
    $('#fAk').placeholder = account ? '留空则不修改（当前 ' + (account.ak || '****') + '）' : '华为云 Access Key';
    $('#fSk').placeholder = account ? '留空则不修改' : '华为云 Secret Key';
    $('#fToken').placeholder = account ? '留空则不修改' : '登录后的 access token';
    $('#editHint').hidden = !account;
    $('#tokenHint').hidden = !account;
    syncAccountFields();
    if (account && account.site) $('#fSite').value = account.site;
    MxModal.open('accountModal');
  }

  async function saveAccount() {
    const editing = state.editing;
    const provider = $('#fProvider').value;
    const codearts = prov(provider).auth === 'aksk';
    const id = $('#fId').value.trim();
    const ak = $('#fAk').value.trim();
    const sk = $('#fSk').value.trim();
    const token = $('#fToken').value.trim();
    const site = $('#fSite').value;
    const btn = $('#saveAccountBtn');
    btn.disabled = true;
    state.mutating += 1;
    try {
      if (editing) {
        const body = {};
        if (codearts) { if (ak) body.ak = ak; if (sk) body.sk = sk; }
        else { if (token) body.token = token; if (site) body.site = site; }
        await api('/api/accounts/' + encodeURIComponent(editing), { method: 'PATCH', body: JSON.stringify(body) });
        delete state.probes[editing];
        toast('success', '账号已更新');
      } else {
        if (codearts && (!ak || !sk)) { toast('warning', '请填写 Access Key 和 Secret Key'); return; }
        if (!codearts && !token) { toast('warning', '请填写 access token'); return; }
        const body = { id, provider };
        if (codearts) { body.ak = ak; body.sk = sk; } else { body.token = token; if (site) body.site = site; }
        await api('/api/accounts', { method: 'POST', body: JSON.stringify(body) });
        toast('success', '账号已添加');
      }
      MxModal.close('accountModal');
    } catch (e) {
      toast('error', '保存失败：' + e.message);
      return;
    } finally {
      btn.disabled = false;
      state.mutating -= 1;
    }
    await loadStatus(true);
  }

  async function deleteAccount(id) {
    let ok = false;
    try {
      ok = await MxModal.confirm({
        title: '删除账号',
        message: '确定删除账号 "' + escapeHtml(String(id).slice(0, 12)) + '…"？该操作会写回 accounts.json。',
        type: 'danger',
      });
    } catch (_) { ok = false; }
    if (!ok) return;
    state.mutating += 1;
    try {
      await api('/api/accounts/' + encodeURIComponent(id), { method: 'DELETE' });
      delete state.probes[id];
      toast('success', '账号已删除');
    } catch (e) {
      toast('error', '删除失败：' + e.message);
    } finally {
      state.mutating -= 1;
    }
    await loadStatus(true);
  }

  async function toggleAccount(id, enabled) {
    state.mutating += 1;
    try {
      await api('/api/accounts/' + encodeURIComponent(id), { method: 'PATCH', body: JSON.stringify({ enabled }) });
      toast('success', '账号 ' + String(id).slice(0, 10) + (enabled ? ' 已启用' : ' 已停用'));
    } catch (e) {
      toast('error', '操作失败：' + e.message);
    } finally {
      state.mutating -= 1;
    }
    await loadStatus(true);
  }

  async function probeAccount(id) {
    const probe = state.probes[id];
    if (probe && probe.loading) return;
    state.probes[id] = { loading: true, ok: false, text: '正在探测…' };
    renderRoute();
    try {
      const r = await api('/api/accounts/' + encodeURIComponent(id) + '/test', { method: 'POST' });
      const cost = r.elapsed_ms != null ? '，耗时 ' + fmtLatency(r.elapsed_ms) : '';
      state.probes[id] = r.ok
        ? { loading: false, ok: true, text: '连通正常，上游返回 ' + r.model_count + ' 个模型' + cost }
        : { loading: false, ok: false, text: '探测失败：' + (r.error || '未知错误') + cost };
      toast(r.ok ? 'success' : 'error', '账号 ' + String(id).slice(0, 10) + (r.ok ? ' 连通正常' : ' 探测失败'));
    } catch (e) {
      state.probes[id] = { loading: false, ok: false, text: '探测失败：' + e.message };
      toast('error', '探测失败：' + e.message);
    }
    renderRoute();
  }

  async function syncModels(provider) {
    const key = provider || 'all';
    if (state.syncBusy[key]) return;
    state.syncBusy[key] = true;
    renderRoute();
    try {
      const q = provider ? '?provider=' + encodeURIComponent(provider) : '';
      const r = await api('/api/refresh' + q, { method: 'POST' });
      const failed = (r.accounts || []).filter((a) => !a.ok);
      if (failed.length) toast('warning', '同步完成，' + failed.length + ' 个账号失败：' + failed.map((a) => String(a.account).slice(0, 10)).join('、'));
      else toast('success', '同步完成，' + (r.accounts || []).length + ' 个账号');
    } catch (e) {
      toast('error', '同步失败：' + e.message);
    } finally {
      state.syncBusy[key] = false;
    }
    await loadStatus(true);
  }

  async function saveRotation(strategy) {
    if ((state.rotation && state.rotation.strategy) === strategy) return;
    state.mutating += 1;
    try {
      await api('/api/rotation', { method: 'POST', body: JSON.stringify({ strategy }) });
      toast('success', '选号策略已切换');
      await loadRotation();
    } catch (e) {
      toast('error', '切换失败：' + e.message);
    } finally {
      state.mutating -= 1;
    }
    await loadStatus(true);
  }

  // ───────── 动作：OAuth 登录 ─────────

  function persistOauth() {
    try {
      const o = state.oauth;
      if (o && o.sessionId) sessionStorage.setItem(OAUTH_STORE, JSON.stringify(o));
      else sessionStorage.removeItem(OAUTH_STORE);
    } catch (_) { /* 隐私模式下 sessionStorage 可能不可用 */ }
  }

  function stopOauthPolling() {
    if (state.oauthTimer) { clearInterval(state.oauthTimer); state.oauthTimer = null; }
  }

  function renderOauthModal() {
    const o = state.oauth;
    if (!o) return;
    const p = prov(o.provider);
    $('#oauthModalTitle').textContent = '登录 ' + p.label;
    $('#oauthHint').textContent = o.hint || '';
    $('#oauthSpinner').classList.toggle('idle', !o.busy);
    $('#oauthLinkBtn').hidden = !o.authUrl || o.failed;
    $('#oauthRetryBtn').hidden = !o.failed;
    $('#oauthCallbackWrap').hidden = !(o.flow === 'callback' && o.sessionId && !o.failed);
  }

  function clearOauth() {
    stopOauthPolling();
    state.oauth = null;
    persistOauth();
  }

  function cancelOauth() {
    if (!state.oauth) return;
    clearOauth();
  }

  async function startOauth(provider, site) {
    stopOauthPolling();
    state.oauth = { provider, site: site || '', sessionId: '', flow: '', authUrl: '', hint: '正在发起授权…', busy: true, failed: false };
    persistOauth();
    renderOauthModal();
    MxModal.open('oauthModal');
    try {
      const data = await api('/api/oauth/start', { method: 'POST', body: JSON.stringify({ provider, site: site || null }) });
      const o = state.oauth;
      if (!o || o.provider !== provider) return; // 期间被关闭或重新发起
      o.sessionId = data.session_id;
      o.flow = data.flow;
      o.authUrl = data.auth_url || '';
      o.busy = false;
      o.hint = data.flow === 'callback'
        ? '授权页已打开。完成登录后，把浏览器地址栏里的整条链接粘贴到下方。'
        : '授权页已打开，完成登录后会自动回到这里。';
      if (!data.opened && !isAndroid) o.hint += ' 没有弹出窗口的话，点下面的按钮手动打开。';
      persistOauth();
      renderOauthModal();
      if (isAndroid && o.authUrl) { location.assign(o.authUrl); return; }
      pollOauth();
    } catch (e) {
      const o = state.oauth;
      if (!o || o.provider !== provider) return;
      o.busy = false;
      o.failed = true;
      o.hint = '发起登录失败：' + e.message;
      persistOauth();
      renderOauthModal();
    }
  }

  function pollOauth() {
    stopOauthPolling();
    let tries = 0;
    state.oauthTimer = setInterval(async () => {
      const o = state.oauth;
      if (!o || !o.sessionId) { stopOauthPolling(); return; }
      tries += 1;
      if (tries > 150) {
        stopOauthPolling();
        o.busy = false;
        o.failed = true;
        o.hint = '登录超时，请重新发起。';
        persistOauth();
        renderOauthModal();
        return;
      }
      try {
        const res = await api('/api/oauth/poll', { method: 'POST', body: JSON.stringify({ session_id: o.sessionId }) });
        if (res.status === 'done') {
          finishOauth(res.user_name);
        } else if (res.status === 'error') {
          stopOauthPolling();
          o.busy = false;
          o.failed = true;
          o.hint = '登录失败：' + (res.error || '');
          persistOauth();
          renderOauthModal();
          toast('error', o.hint);
        }
      } catch (_) { /* 网络抖动：下一轮再试 */ }
    }, 2000);
  }

  function finishOauth(userName) {
    clearOauth();
    MxModal.close('oauthModal');
    toast('success', '登录成功' + (userName ? '：' + userName : ''));
    loadStatus(true);
  }

  async function submitOauthCallback() {
    const o = state.oauth;
    const input = $('#oauthCallbackInput');
    if (!o || !o.sessionId) return;
    const link = input.value.trim();
    if (!link) { toast('warning', '请先粘贴回调链接'); return; }
    const btn = $('#oauthCallbackSubmit');
    btn.disabled = true;
    try {
      const res = await api('/api/oauth/callback', { method: 'POST', body: JSON.stringify({ session_id: o.sessionId, link }) });
      if (res.status === 'done') {
        input.value = '';
        finishOauth(res.user_name);
      } else {
        o.busy = false;
        o.failed = true;
        o.hint = '登录失败：' + (res.error || '');
        persistOauth();
        renderOauthModal();
      }
    } catch (e) {
      toast('error', '提交失败：' + e.message);
    } finally {
      btn.disabled = false;
    }
  }

  function resumeOauth() {
    let saved = null;
    try { saved = JSON.parse(sessionStorage.getItem(OAUTH_STORE) || 'null'); } catch (_) { saved = null; }
    if (!saved || !saved.sessionId) return;
    // Android 上跳转授权页会让页面卸载，回来后接着轮询原来的会话。
    state.oauth = Object.assign({ busy: false, failed: false, hint: '正在等待授权完成…' }, saved, { busy: false });
    renderOauthModal();
    MxModal.open('oauthModal');
    pollOauth();
  }

  // ───────── 动作：模型测试 ─────────

  async function runTest() {
    if (state.testing) return;
    const model = state.selectedModel;
    if (!model) { toast('warning', '请先选择模型'); openPicker(); return; }
    const prompt = $('#testPrompt').value.trim() || '只回复两个字：成功';
    state.testing = true;
    state.testResult = null;
    renderTestPanel();
    try {
      state.testResult = await api('/api/test', { method: 'POST', body: JSON.stringify({ model, prompt, max_tokens: 512 }) });
      toast(state.testResult.ok ? 'success' : 'error', state.testResult.ok ? '测试通过' : '测试失败');
    } catch (e) {
      state.testResult = { ok: false, error: e.message };
      toast('error', '测试失败：' + e.message);
    } finally {
      state.testing = false;
    }
    renderTestPanel();
  }

  // ───────── 路由 ─────────

  function parseHash() {
    const raw = (location.hash || '').replace(/^#/, '');
    const parts = raw.split('?');
    let route = parts[0] || 'overview';
    let tab = null;
    if (ROUTE_ALIASES[route]) { tab = ROUTE_ALIASES[route][1]; route = ROUTE_ALIASES[route][0]; }
    if (!ROUTES.includes(route)) route = 'overview';
    let provider = 'all';
    try {
      const p = new URLSearchParams(parts[1] || '').get('p');
      if (p && state.providers.some((x) => x.id === p)) provider = p;
    } catch (_) { /* 忽略非法查询串 */ }
    return { route, tab, provider };
  }

  function applyRoute() {
    const r = parseHash();
    const changed = r.route !== state.route;
    state.route = r.route;
    if (r.tab) state.tab = r.tab;
    state.providerFilter = r.provider;
    $$('.route').forEach((el) => { el.hidden = el.id !== 'route-' + state.route; });
    $$('[data-route]').forEach((el) => el.classList.toggle('active', el.dataset.route === state.route));
    document.title = ROUTE_TITLES[state.route] + ' · CodeArts2API';
    if (changed) { const main = $('#main'); if (main) main.scrollTop = 0; }
    renderAll();
    loadRouteData();
  }

  function go(route, provider) {
    const p = provider || state.providerFilter;
    const hash = '#' + route + (p && p !== 'all' ? '?p=' + p : '');
    if (location.hash === hash) applyRoute();
    else location.hash = hash;
  }

  function loadRouteData() {
    switch (state.route) {
      case 'overview': loadOverviewUsage(); break;
      case 'accounts': if (!state.rotation) loadRotation().then(renderRoute); break;
      case 'usage': loadUsage(); break;
      case 'huawei': if (state.tab === 'quota') loadQuota(false); else loadCheckin(); break;
      case 'connect': if (isAndroid) loadMobileConnection(); else loadAccessSettings(); break;
      default: break;
    }
  }

  // ───────── 事件 ─────────

  function bindEvents() {
    window.addEventListener('hashchange', applyRoute);

    document.addEventListener('click', async (e) => {
      const t = e.target;
      if (!(t instanceof Element)) return;

      // 关闭按钮：miuix 的 MxModal 只认 id，且没有任何脚本绑定 [data-close-modal]。
      const close = t.closest('[data-close-modal]');
      if (close) {
        const overlay = close.closest('.mx-modal-overlay');
        if (overlay) {
          if (overlay.id === 'accountModal') state.editing = null;
          MxModal.close(overlay.id);
        }
        return;
      }

      const route = t.closest('[data-route]');
      if (route) { e.preventDefault(); go(route.dataset.route); return; }

      const goEl = t.closest('[data-go]');
      if (goEl) { e.preventDefault(); go(goEl.dataset.go, goEl.dataset.provider || 'all'); return; }

      const rail = t.closest('[data-rail]');
      if (rail) { go('accounts', rail.dataset.rail); return; }

      const pick = t.closest('[data-pick]');
      if (pick) { go(state.route, pick.dataset.pick); return; }

      const copy = t.closest('[data-copy]');
      if (copy) {
        const raw = copy.dataset.copy;
        const src = raw.startsWith('#') ? $(raw) : null;
        const text = src ? src.textContent : raw;
        const ok = await copyText(text);
        if (ok) {
          const old = copy.innerHTML;
          copy.innerHTML = ICON.check;
          copy.classList.add('copied');
          setTimeout(() => { copy.innerHTML = old; copy.classList.remove('copied'); }, 1200);
        }
        toast(ok ? 'success' : 'error', ok ? '已复制' : '复制失败');
        return;
      }

      const login = t.closest('[data-login]');
      if (login) {
        const pid = login.dataset.login;
        const sel = $(`[data-site-for="${pid}"]`);
        startOauth(pid, sel ? sel.value : '');
        return;
      }

      const add = t.closest('[data-add]');
      if (add) { openAccountModal(add.dataset.add, null); return; }

      const edit = t.closest('[data-edit]');
      if (edit) {
        const account = ((state.status && state.status.accounts) || []).find((a) => a.id === edit.dataset.edit);
        if (account) openAccountModal(account.provider, account);
        return;
      }

      const del = t.closest('[data-del]');
      if (del) { deleteAccount(del.dataset.del); return; }

      const probe = t.closest('[data-probe]');
      if (probe) { probeAccount(probe.dataset.probe); return; }

      const sync = t.closest('[data-sync]');
      if (sync) { syncModels(sync.dataset.sync); return; }

      const strategy = t.closest('[data-strategy]');
      if (strategy) { saveRotation(strategy.dataset.strategy); return; }

      const tryModel = t.closest('[data-try]');
      if (tryModel) { selectModel(tryModel.dataset.try, true); return; }

      const modelItem = t.closest('[data-model]');
      if (modelItem) { selectModel(modelItem.dataset.model, false); return; }

      const channel = t.closest('[data-channel]');
      if (channel) {
        state.modelChannel = channel.dataset.channel;
        $$('#channelFilter [data-channel]').forEach((b) => b.classList.toggle('active', b === channel));
        renderModels();
        return;
      }

      const hours = t.closest('[data-hours]');
      if (hours) { state.usageHours = Number(hours.dataset.hours); renderUsage(); loadUsage(); return; }

      const view = t.closest('[data-usage-view]');
      if (view) { state.usageView = view.dataset.usageView; renderUsage(); return; }

      const tab = t.closest('[data-tab]');
      if (tab) { state.tab = tab.dataset.tab; renderHuawei(); loadRouteData(); return; }

      const snippet = t.closest('[data-snippet]');
      if (snippet) { state.snippet = snippet.dataset.snippet; renderConnect(); return; }

      if (t.closest('#modelPickerBtn')) { const pop = $('#modelPickerPop'); if (pop.hidden) openPicker(); else closePicker(); return; }

      if (t.closest('#runTestBtn')) { runTest(); return; }
      if (t.closest('#refreshQuotaBtn')) { loadQuota(true); return; }
      if (t.closest('#runCheckinBtn')) { runCheckin(); return; }
      if (t.closest('#refreshBtn')) { syncModels(null); return; }
      if (t.closest('#saveAccountBtn')) { saveAccount(); return; }
      if (t.closest('#oauthLinkBtn')) { const o = state.oauth; if (o && o.authUrl) window.open(o.authUrl, '_blank', 'noopener'); return; }
      if (t.closest('#oauthRetryBtn')) { const o = state.oauth; if (o) startOauth(o.provider, o.site); return; }
      if (t.closest('#oauthCallbackSubmit')) { submitOauthCallback(); return; }
      if (t.closest('#saveAccessBtn')) { saveAccessSettings(); return; }
      if (t.closest('#logoutBtn')) { logoutAdmin(); return; }

      if (!t.closest('#modelPicker')) closePicker();
    });

    document.addEventListener('change', (e) => {
      const t = e.target;
      if (!(t instanceof Element)) return;
      if (t.matches('[data-toggle]')) { toggleAccount(t.dataset.toggle, t.checked); return; }
      if (t.id === 'fProvider') syncAccountFields();
      // 站点选择要熬过 20 秒一次的状态轮询：重绘不能把用户刚选的值刷回默认。
      if (t.matches('[data-site-for]')) state.sitePick[t.dataset.siteFor] = t.value;
      if (t.id === 'lanEnabled') $('#lanCurrentPasswordWrap').hidden = $('#lanEnabled').checked;
      if (t.id === 'connModel') renderConnect();
    });

    document.addEventListener('input', (e) => {
      const t = e.target;
      if (t.id === 'modelFilter') { state.modelQuery = t.value; renderModels(); }
      if (t.id === 'modelPickerSearch') renderPicker();
    });

    document.addEventListener('keydown', (e) => {
      const t = e.target;
      const typing = t instanceof Element && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT');
      if (e.key === '/' && !typing && state.route === 'models') { e.preventDefault(); $('#modelFilter').focus(); return; }
      if (e.key === 'Escape') { closePicker(); return; }
      if (t && t.id === 'modelPickerSearch') {
        const items = $$('#modelPickerList .picker-item');
        if (!items.length) return;
        const cur = items.findIndex((el) => el.classList.contains('hl'));
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          e.preventDefault();
          const next = e.key === 'ArrowDown' ? Math.min(items.length - 1, cur + 1) : Math.max(0, cur <= 0 ? 0 : cur - 1);
          items.forEach((el, i) => el.classList.toggle('hl', i === next));
          items[next].scrollIntoView({ block: 'nearest' });
        } else if (e.key === 'Enter') {
          e.preventDefault();
          const el = items[cur >= 0 ? cur : 0];
          if (el) selectModel(el.dataset.model, false);
        }
      }
    });

    // OAuth 弹窗被关掉（按钮、遮罩、Esc 都算）时结束轮询并丢弃会话。
    const oauthOverlay = $('#oauthModal');
    if (oauthOverlay && window.MutationObserver) {
      new MutationObserver(() => {
        if (!oauthOverlay.classList.contains('open')) cancelOauth();
      }).observe(oauthOverlay, { attributes: true, attributeFilter: ['class'] });
    }
  }

  // ───────── 启动 ─────────

  async function boot() {
    bindEvents();
    // 局域网卡片是桌面端专属：Android 网关没有 /api/access/*，点保存只会拿到 index.html
    // 并假报成功，还会把上面显示的真实 API Key 覆盖成 codearts。
    if (isAndroid) { const card = $('#desktopAccessCard'); if (card) card.hidden = true; }
    await loadProviders();
    applyRoute();
    await loadStatus(false);
    resumeOauth();
    setInterval(() => {
      state.tick += 1;
      loadStatus(true);
      if (state.route === 'usage') loadUsage();
      else if (state.route === 'overview' && state.tick % 3 === 0) loadOverviewUsage();
    }, 20000);
  }

  boot();
})();