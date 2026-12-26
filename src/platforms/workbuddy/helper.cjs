// 栖木 · WorkBuddy 凭据与积分助手。
// 内嵌在 cadt-perch.exe 中，由客户端自带的 Electron 运行时（ELECTRON_RUN_AS_NODE=1）执行；
// 只通过 stdin/stdout 交换 JSON，密钥与明文 token 只留在本进程内存，不写日志、不落盘。

'use strict';

const fs = require('node:fs');
const crypto = require('node:crypto');
const http = require('node:http');
const https = require('node:https');
const tls = require('node:tls');

const TRUSTED_DOMAINS = new Set(['www.workbuddy.cn', 'www.codebuddy.cn', 'www.workbuddy.ai']);
const REQUEST_TIMEOUT_MS = 8000;
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;

function emit(value) {
  process.stdout.write(JSON.stringify(value));
}

function languageFor(domain) {
  return domain.endsWith('.ai') ? 'en' : 'zh';
}

function authHeaders(domain, token, userId, enterpriseId) {
  const headers = {
    'Content-Type': 'application/json',
    'Accept-Language': languageFor(domain),
    Authorization: `Bearer ${token}`,
    'X-User-Id': userId,
    'X-Domain': domain,
  };
  if (enterpriseId) {
    headers['X-Enterprise-Id'] = enterpriseId;
    headers['X-Tenant-Id'] = enterpriseId;
  }
  return headers;
}

// 栖木在账号设为「跟随系统代理」时传入系统代理 host:port；未设置时保持 fetch 默认直连。
function proxyAddress() {
  const raw = String(process.env.CADT_WORKBUDDY_PROXY || '').trim();
  if (!raw) return null;
  const match = raw.match(/^(?:https?:\/\/)?(\[[^\]]+\]|[^:/]+):(\d{1,5})$/i);
  if (!match) return null;
  const port = Number(match[2]);
  return port > 0 && port <= 65535 ? { host: match[1], port } : null;
}

function proxyPostJson(url, headers, proxy) {
  return new Promise((resolve, reject) => {
    const target = new URL(url);
    const authority = `${target.hostname}:${target.port || 443}`;
    const connect = http.request({
      host: proxy.host,
      port: proxy.port,
      method: 'CONNECT',
      path: authority,
      headers: { Host: authority },
    });
    let settled = false;
    const fail = (error) => {
      if (settled) return;
      settled = true;
      reject(error);
    };
    connect.setTimeout(REQUEST_TIMEOUT_MS, () => connect.destroy(new Error('proxy timeout')));
    connect.once('error', fail);
    connect.once('connect', (response, socket) => {
      if (response.statusCode !== 200) {
        socket.destroy();
        fail(new Error(`proxy status ${response.statusCode}`));
        return;
      }
      const secure = tls.connect({ socket, servername: target.hostname });
      secure.once('error', fail);
      secure.once('secureConnect', () => {
        const req = https.request(
          {
            method: 'POST',
            host: target.hostname,
            port: target.port || 443,
            path: `${target.pathname}${target.search}`,
            headers: { ...headers, Host: target.host, Connection: 'close' },
            agent: false,
            createConnection: (_options, callback) => {
              callback(null, secure);
            },
          },
          (res) => {
            const chunks = [];
            let size = 0;
            res.on('data', (chunk) => {
              size += chunk.length;
              if (size > MAX_RESPONSE_BYTES) {
                req.destroy(new Error('response too large'));
                return;
              }
              chunks.push(chunk);
            });
            res.once('end', () => {
              if (settled) return;
              settled = true;
              const status = res.statusCode || 0;
              resolve({
                status,
                ok: status >= 200 && status < 300,
                json: async () => JSON.parse(Buffer.concat(chunks).toString('utf8')),
              });
            });
            res.once('error', fail);
          },
        );
        req.setTimeout(REQUEST_TIMEOUT_MS, () => req.destroy(new Error('request timeout')));
        req.once('error', fail);
        req.end('{}');
      });
    });
    connect.end();
  });
}

async function postJson(domain, path, token, userId, enterpriseId) {
  const url = `https://${domain}${path}`;
  const headers = authHeaders(domain, token, userId, enterpriseId);
  const proxy = proxyAddress();
  if (proxy) return proxyPostJson(url, headers, proxy);
  const response = await fetch(url, {
    method: 'POST',
    body: '{}',
    redirect: 'error',
    signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    headers,
  });
  return response;
}

function normalizeDomain(field) {
  return String((field && field.domain) || '').trim().toLowerCase();
}

function personalTotal(data) {
  if (!data || !Array.isArray(data.Packages)) throw new Error('summary unavailable');
  let total = 0;
  for (const pack of data.Packages) {
    const raw = pack ? pack.CycleRemainCapacity : undefined;
    const amount = Number(raw);
    if (raw == null || !Number.isFinite(amount) || amount < 0) {
      throw new Error('summary capacity invalid');
    }
    total += amount;
  }
  return total;
}

function enterpriseResult(body) {
  const data = (body && body.data && body.data.data) || (body && body.data) || body;
  if (!data) throw new Error('usage unavailable');
  if (data.limitNum === -1) return { status: 'unlimited' };
  const limit = Number(data.limitNum);
  const used = data.credit == null ? 0 : Number(data.credit);
  if (!Number.isFinite(limit) || limit < 0 || !Number.isFinite(used) || used < 0) {
    throw new Error('usage invalid');
  }
  return { status: 'ok', credits: Math.max(0, limit - used) };
}

async function fetchCredits(field, token) {
  const domain = normalizeDomain(field);
  if (!TRUSTED_DOMAINS.has(domain)) return { status: 'unavailable' };
  if (!token) return { status: 'needs_login' };
  const enterpriseId = typeof field.enterpriseId === 'string' ? field.enterpriseId : '';
  try {
    const endpoint = enterpriseId
      ? '/v2/billing/meter/get-enterprise-user-usage'
      : '/billing/meter/get-user-resource-summary';
    const response = await postJson(domain, endpoint, token, field.userId, enterpriseId);
    if (response.status === 429) return { status: 'limited' };
    if (response.status === 401 || response.status === 403) return { status: 'needs_login' };
    if (!response.ok) return { status: 'unavailable' };
    const body = await response.json();
    if (body && body.code != null && body.code !== 0) return { status: 'unavailable' };
    if (enterpriseId) return enterpriseResult(body);
    return { status: 'ok', credits: personalTotal(body && body.data) };
  } catch {
    return { status: 'unavailable' };
  }
}

// 每日签到（“Buddy 加油站”）：查询与领取使用与积分相同的 Bearer 头。
// 领取接口在今日已领时以 HTTP 400 + code 10001 返回，属于正常业务结果，需先解析响应体。
async function checkinBody(field, token, path) {
  const domain = normalizeDomain(field);
  if (!TRUSTED_DOMAINS.has(domain)) return { ok: false, status: 'unavailable' };
  if (!token) return { ok: false, status: 'needs_login' };
  try {
    const response = await postJson(domain, path, token, field.userId, '');
    if (response.status === 429) return { ok: false, status: 'limited' };
    if (response.status === 401 || response.status === 403) return { ok: false, status: 'needs_login' };
    const body = await response.json().catch(() => null);
    if (!body || (!response.ok && !(response.status === 400 && body.code === 10001))) {
      return { ok: false, status: 'unavailable' };
    }
    return { ok: true, body };
  } catch {
    return { ok: false, status: 'unavailable' };
  }
}

function statusFromCheckinBody(body) {
  if (!body || body.code !== 0 || !body.data) return 'unavailable';
  // 不能把接口变动、缺字段、类型不符当作“可领取”。
  const { active, today_checked_in: checked } = body.data;
  if (active === false || active === 0) return 'inactive';
  if (active !== true && active !== 1) return 'unavailable';
  if (checked === true || checked === 1) return 'claimed';
  return checked === false || checked === 0 ? 'available' : 'unavailable';
}

async function queryCheckin(field, token) {
  const outcome = await checkinBody(field, token, '/billing/meter/checkin-activity-status');
  if (!outcome.ok) return { status: outcome.status };
  return { status: statusFromCheckinBody(outcome.body) };
}

async function claimCheckin(field, token) {
  const outcome = await checkinBody(field, token, '/billing/meter/daily-checkin');
  if (!outcome.ok) return { status: outcome.status };
  const code = outcome.body && outcome.body.code;
  let status;
  if (code === 0) status = 'claimed';
  else if (code === 10001) status = 'already_claimed';
  else return { status: 'unavailable' };
  // 单账号由应用层刷新；批量只刷新成功账号的积分，不在写入后重复探测。
  return { status };
}

// 5.13+ 的信封：AES-256-GCM（suite 名 sym-v1），AAD 按客户端 framing 规则拼装。
const AAD_PREFIX = Buffer.from('WB-AAD\0', 'ascii');
const FRAMINGS = {
  file: { id: 1, tag: 'WBEF1' },
  field: { id: 2, tag: 'WBEV1' },
  record: { id: 3, tag: 'WBER1' },
  stream: { id: 4, tag: 'WBES1' },
};

function be32(value) {
  const bytes = Buffer.alloc(4);
  bytes.writeUInt32BE(value >>> 0);
  return bytes;
}

function framed(text) {
  const bytes = Buffer.from(String(text), 'utf8');
  return Buffer.concat([be32(bytes.length), bytes]);
}

function aadFor(keyId, suite, framingName) {
  const framing = FRAMINGS[framingName] || FRAMINGS.field;
  return Buffer.concat([
    AAD_PREFIX,
    Buffer.from([1]),
    framed(framing.tag),
    framed('sym-v1'),
    be32(suite),
    framed(keyId),
    Buffer.from([framing.id, 0, 0]),
  ]);
}

function decodeStandardEnvelope(serialized) {
  const parsed = JSON.parse(serialized.toString('utf8'));
  return {
    keyId: parsed.keyId,
    suite: parsed.suite,
    nonce: Buffer.from(parsed.nonce || '', 'base64'),
    authTag: Buffer.from(parsed.authTag || '', 'base64'),
    ciphertext: Buffer.from(parsed.ciphertext || '', 'base64'),
  };
}

// 旧版 reader 可能返回 Buffer，统一转成 UTF-8 文本再交给 JSON。
function toText(value) {
  return Buffer.isBuffer(value) ? value.toString('utf8') : String(value);
}

function openStandard(key, serialized, framingName) {
  const envelope = decodeStandardEnvelope(serialized);
  if (!key || envelope.keyId !== key.keyId) throw new Error('key mismatch');
  const opener = crypto.createDecipheriv('aes-256-gcm', key.key, envelope.nonce, {
    authTagLength: 16,
  });
  opener.setAAD(aadFor(envelope.keyId, envelope.suite, framingName || 'field'));
  opener.setAuthTag(envelope.authTag);
  return Buffer.concat([opener.update(envelope.ciphertext), opener.final()]).toString('utf8');
}

// 按模块导出的不同版本布局取密钥能力；密钥只在本次子进程内使用。
function loadReader(modulePaths) {
  const binding = process._linkedBinding('electron_browser_workbuddy_storage');
  const capabilitySource = binding.loggerGet();
  for (const modulePath of modulePaths) {
    let mod;
    try {
      mod = require(modulePath);
    } catch {
      continue;
    }
    if (!mod) continue;
    // 5.13+：只保留取密钥能力（B），reader 类在 5.13 已移除，由本助手打开标准信封。
    if (typeof mod.B === 'function') {
      try {
        const capability = mod.B(capabilitySource);
        const symmetric = capability && capability.symmetric;
        if (symmetric && symmetric.status === 'available') {
          const key = symmetric.value;
          return {
            key,
            open: (serialized) => openStandard(key, serialized, 'field'),
          };
        }
      } catch {
        // 尝试下一个模块布局
      }
    }
    // 5.12.x：惰性初始化的 reader 类。
    if (typeof mod.m === 'function') {
      try {
        mod.m();
      } catch {
        // 不是这个初始化函数
      }
    }
    if (typeof mod.p === 'function' && typeof mod.x === 'function' && typeof mod._ === 'function') {
      try {
        const capability = mod._(capabilitySource).symmetric;
        if (capability && capability.status === 'available') {
          const reader = new mod.p(capability.value);
          return {
            key: capability.value,
            open: (serialized) => toText(reader.open(mod.x(serialized), { framing: 'field' })),
          };
        }
      } catch {
        // 尝试下一个模块布局
      }
    }
    if (
      typeof mod.s === 'function' &&
      typeof mod.T === 'function' &&
      typeof mod.v === 'function' &&
      typeof mod.E === 'function'
    ) {
      try {
        mod.s();
        const capability = mod.T(capabilitySource).symmetric;
        if (capability && capability.status === 'available') {
          const reader = new mod.v(capability.value);
          return {
            key: capability.value,
            open: (serialized) => toText(reader.open(mod.E(serialized), { framing: 'field' })),
          };
        }
      } catch {
        // 尝试下一个模块布局
      }
    }
  }
  return null;
}

function makeFieldReader(modulePaths) {
  let reader = null;
  let attempted = false;
  return {
    read(field) {
      if (typeof field === 'string') return field;
      if (!field || typeof field !== 'object' || field.$wbEncrypted !== 1 || field.scheme) {
        throw new Error('unsupported field');
      }
      if (!attempted) {
        attempted = true;
        reader = loadReader(modulePaths);
      }
      if (!reader) throw new Error('credential reader unavailable');
      return reader.open(Buffer.from(field.envelope || '', 'base64'));
    },
    dispose() {
      try {
        if (reader && reader.key && Buffer.isBuffer(reader.key.key)) reader.key.key.fill(0);
      } catch {
        // 清理失败不影响结果
      }
    },
  };
}

async function handleNetwork(mode, field, token) {
  if (mode === 'credits') return fetchCredits(field, token);
  if (mode === 'checkin-status') return queryCheckin(field, token);
  return claimCheckin(field, token);
}

async function main() {
  const modules = String(process.argv[2] || '').split('|').filter(Boolean);
  const mode = String(process.argv[3] || 'phones');
  const network = mode === 'credits' || mode === 'checkin-status' || mode === 'checkin-claim';
  let fields = {};
  try {
    const raw = fs.readFileSync(0, 'utf8');
    const parsed = JSON.parse(raw);
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) fields = parsed;
  } catch {
    emit({});
    return;
  }
  const result = {};
  const reader = makeFieldReader(modules);
  await Promise.all(
    Object.entries(fields).map(async ([accountId, field]) => {
      try {
        if (!network) {
          result[accountId] = reader.read(field);
          return;
        }
        if (!field || typeof field !== 'object') {
          result[accountId] = { status: 'unavailable' };
          return;
        }
        if (typeof field.accessToken === 'string' && !field.accessToken.trim()) {
          result[accountId] = { status: 'needs_login' };
          return;
        }
        const token = reader.read(field.accessToken);
        if (!token) {
          result[accountId] = { status: 'needs_login' };
          return;
        }
        const context = Object.assign({}, field, { userId: field.userId || accountId });
        result[accountId] = await handleNetwork(mode, context, token);
      } catch {
        if (network) result[accountId] = { status: 'unavailable' };
      }
    }),
  );
  reader.dispose();
  emit(result);
}

main().catch(() => {
  emit({});
});
