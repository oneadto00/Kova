// Kova Official Built-in Module: Software Engineering General Utilities
// Pure QuickJS + Cross-Platform Kernel Exec (macOS / Linux / Windows)

const BASE64_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

function utf8ToBytes(str) {
  const out = [];
  for (let i = 0; i < str.length; i++) {
    let cp = str.charCodeAt(i);
    if (cp >= 0xd800 && cp <= 0xdbff && i + 1 < str.length) {
      const next = str.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        cp = 0x10000 + ((cp - 0xd800) << 10) + (next - 0xdc00);
        i++;
      }
    }
    if (cp < 0x80) {
      out.push(cp);
    } else if (cp < 0x800) {
      out.push(0xc0 | (cp >> 6), 0x80 | (cp & 0x3f));
    } else if (cp < 0x10000) {
      out.push(0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
    } else {
      out.push(
        0xf0 | (cp >> 18),
        0x80 | ((cp >> 12) & 0x3f),
        0x80 | ((cp >> 6) & 0x3f),
        0x80 | (cp & 0x3f)
      );
    }
  }
  return out;
}

function bytesToUtf8(bytes) {
  let out = "";
  let i = 0;
  while (i < bytes.length) {
    const b0 = bytes[i++];
    if (b0 < 0x80) {
      out += String.fromCharCode(b0);
    } else if ((b0 & 0xe0) === 0xc0 && i < bytes.length) {
      const b1 = bytes[i++];
      out += String.fromCharCode(((b0 & 0x1f) << 6) | (b1 & 0x3f));
    } else if ((b0 & 0xf0) === 0xe0 && i + 1 < bytes.length) {
      const b1 = bytes[i++];
      const b2 = bytes[i++];
      out += String.fromCharCode(((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f));
    } else if ((b0 & 0xf8) === 0xf0 && i + 2 < bytes.length) {
      const b1 = bytes[i++];
      const b2 = bytes[i++];
      const b3 = bytes[i++];
      let cp = ((b0 & 0x07) << 18) | ((b1 & 0x3f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f);
      cp -= 0x10000;
      out += String.fromCharCode(0xd800 + (cp >> 10), 0xdc00 + (cp & 0x3ff));
    } else {
      out += "\uFFFD";
    }
  }
  return out;
}

function base64Encode(str) {
  const bytes = utf8ToBytes(str);
  let out = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const b0 = bytes[i];
    const b1 = i + 1 < bytes.length ? bytes[i + 1] : 0;
    const b2 = i + 2 < bytes.length ? bytes[i + 2] : 0;
    const triplet = (b0 << 16) | (b1 << 8) | b2;
    out += BASE64_CHARS[(triplet >> 18) & 0x3f];
    out += BASE64_CHARS[(triplet >> 12) & 0x3f];
    out += i + 1 < bytes.length ? BASE64_CHARS[(triplet >> 6) & 0x3f] : "=";
    out += i + 2 < bytes.length ? BASE64_CHARS[triplet & 0x3f] : "=";
  }
  return out;
}

function base64DecodeToBytes(raw) {
  const cleaned = String(raw).trim().replace(/-/g, "+").replace(/_/g, "/").replace(/\s+/g, "");
  const padded = cleaned.length % 4 === 0 ? cleaned : cleaned + "=".repeat(4 - (cleaned.length % 4));
  const bytes = [];
  for (let i = 0; i < padded.length; i += 4) {
    const c0 = BASE64_CHARS.indexOf(padded[i]);
    const c1 = BASE64_CHARS.indexOf(padded[i + 1]);
    const c2 = padded[i + 2] === "=" ? -1 : BASE64_CHARS.indexOf(padded[i + 2]);
    const c3 = padded[i + 3] === "=" ? -1 : BASE64_CHARS.indexOf(padded[i + 3]);
    if (c0 < 0 || c1 < 0 || (padded[i + 2] !== "=" && c2 < 0) || (padded[i + 3] !== "=" && c3 < 0)) {
      throw new Error("无效的 Base64 字符");
    }
    bytes.push((c0 << 2) | (c1 >> 4));
    if (c2 >= 0) bytes.push(((c1 & 0x0f) << 4) | (c2 >> 2));
    if (c3 >= 0) bytes.push(((c2 & 0x03) << 6) | c3);
  }
  return bytes;
}

function base64Decode(raw) {
  return bytesToUtf8(base64DecodeToBytes(raw));
}

function unicodeEncode(str) {
  let out = "";
  for (let i = 0; i < str.length; i++) {
    const code = str.charCodeAt(i);
    if (code > 127) {
      out += "\\u" + code.toString(16).padStart(4, "0");
    } else {
      out += str[i];
    }
  }
  return out;
}

function unicodeDecode(str) {
  return str.replace(/\\u([0-9a-fA-F]{4})/g, (_, hex) => String.fromCharCode(parseInt(hex, 16)));
}

// Pure JS SHA-256 (FIPS 180-4)
const SHA256_K = [
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

function rotr(x, n) {
  return (x >>> n) | (x << (32 - n));
}

function sha256Hex(str) {
  const msg = utf8ToBytes(str);
  const bitLen = msg.length * 8;
  msg.push(0x80);
  while (msg.length % 64 !== 56) msg.push(0);
  const highBits = Math.floor(bitLen / 0x100000000);
  const lowBits = bitLen >>> 0;
  for (let i = 3; i >= 0; i--) msg.push((highBits >>> (i * 8)) & 0xff);
  for (let i = 3; i >= 0; i--) msg.push((lowBits >>> (i * 8)) & 0xff);

  let h0 = 0x6a09e667;
  let h1 = 0xbb67ae85;
  let h2 = 0x3c6ef372;
  let h3 = 0xa54ff53a;
  let h4 = 0x510e527f;
  let h5 = 0x9b05688c;
  let h6 = 0x1f83d9ab;
  let h7 = 0x5be0cd19;

  const w = new Array(64);
  for (let offset = 0; offset < msg.length; offset += 64) {
    for (let i = 0; i < 16; i++) {
      w[i] =
        ((msg[offset + i * 4] << 24) |
          (msg[offset + i * 4 + 1] << 16) |
          (msg[offset + i * 4 + 2] << 8) |
          msg[offset + i * 4 + 3]) >>>
        0;
    }
    for (let i = 16; i < 64; i++) {
      const s0 = rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ (w[i - 15] >>> 3);
      const s1 = rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ (w[i - 2] >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }

    let a = h0, b = h1, c = h2, d = h3, e = h4, f = h5, g = h6, h = h7;
    for (let i = 0; i < 64; i++) {
      const S1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
      const ch = (e & f) ^ (~e & g);
      const temp1 = (h + S1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const S0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const temp2 = (S0 + maj) >>> 0;
      h = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }

    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
    h5 = (h5 + f) >>> 0;
    h6 = (h6 + g) >>> 0;
    h7 = (h7 + h) >>> 0;
  }

  return [h0, h1, h2, h3, h4, h5, h6, h7]
    .map((v) => v.toString(16).padStart(8, "0"))
    .join("");
}

function crc32Hex(str) {
  const bytes = utf8ToBytes(str);
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    crc ^= bytes[i];
    for (let j = 0; j < 8; j++) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return ((crc ^ 0xffffffff) >>> 0).toString(16).padStart(8, "0");
}

function fnv1aHex(str) {
  const bytes = utf8ToBytes(str);
  let hash = 0x811c9dc5;
  for (let i = 0; i < bytes.length; i++) {
    hash ^= bytes[i];
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

function analyzeJson(node, depth) {
  if (node === null || typeof node !== "object") {
    return { keys: 0, arrays: 0, objects: 0, primitives: 1, maxDepth: depth };
  }
  if (Array.isArray(node)) {
    let keys = 0, arrays = 1, objects = 0, primitives = 0, maxDepth = depth;
    for (const item of node) {
      const sub = analyzeJson(item, depth + 1);
      keys += sub.keys;
      arrays += sub.arrays;
      objects += sub.objects;
      primitives += sub.primitives;
      if (sub.maxDepth > maxDepth) maxDepth = sub.maxDepth;
    }
    return { keys, arrays, objects, primitives, maxDepth };
  }
  const entries = Object.keys(node);
  let keys = entries.length, arrays = 0, objects = 1, primitives = 0, maxDepth = depth;
  for (const k of entries) {
    const sub = analyzeJson(node[k], depth + 1);
    keys += sub.keys;
    arrays += sub.arrays;
    objects += sub.objects;
    primitives += sub.primitives;
    if (sub.maxDepth > maxDepth) maxDepth = sub.maxDepth;
  }
  return { keys, arrays, objects, primitives, maxDepth };
}

function formatLocalDate(d) {
  const pad = (n, len = 2) => String(n).padStart(len, "0");
  return (
    d.getFullYear() +
    "-" +
    pad(d.getMonth() + 1) +
    "-" +
    pad(d.getDate()) +
    " " +
    pad(d.getHours()) +
    ":" +
    pad(d.getMinutes()) +
    ":" +
    pad(d.getSeconds()) +
    "." +
    pad(d.getMilliseconds(), 3)
  );
}

function firstLine(text) {
  return String(text || "")
    .split(/\r?\n/)
    .map((s) => s.trim())
    .find((s) => s.length > 0) || "";
}

function extractPort(addr) {
  const idx = addr.lastIndexOf(":");
  if (idx < 0) return "-";
  return addr.slice(idx + 1);
}

exports.query = function (name) {
  if (name === "envProfiles") {
    return [
      { label: `全部常用工具 (${kova.os}/${kova.arch})`, value: "all" },
      { label: "基础软件工程 (Git/Node/Rust/Python/Docker)", value: "core" },
      { label: "文档与媒体工具链 (Pandoc/Typst/FFmpeg/LibreOffice)", value: "docs" },
    ];
  }
  return null;
};

exports.actions = {
  codec({ input }) {
    const mode = String(input.mode || "base64-encode");
    const text = String(input.text ?? "");
    let result = "";
    try {
      switch (mode) {
        case "base64-encode":
          result = base64Encode(text);
          break;
        case "base64-decode":
          result = base64Decode(text);
          break;
        case "url-encode":
          result = encodeURIComponent(text);
          break;
        case "url-decode":
          result = decodeURIComponent(text);
          break;
        case "unicode-encode":
          result = unicodeEncode(text);
          break;
        case "unicode-decode":
          result = unicodeDecode(text);
          break;
        default:
          return { ok: false, summary: `未知编解码模式: ${mode}`, stdout: "", stderr: "" };
      }
      return {
        ok: true,
        summary: `编解码完成 (${mode}) · 输入 ${text.length} 字符 → 输出 ${result.length} 字符`,
        stdout: result,
        stderr: "",
        data: { mode, inputLength: text.length, outputLength: result.length, result },
      };
    } catch (err) {
      return {
        ok: false,
        summary: `编解码失败：${err.message}`,
        stdout: "",
        stderr: String(err.message || err),
      };
    }
  },

  jwtDecode({ input }) {
    const raw = String(input.token || "").trim().replace(/^Bearer\s+/i, "");
    const parts = raw.split(".");
    if (parts.length < 2 || parts.length > 3) {
      return {
        ok: false,
        summary: "JWT 格式不正确（应为 header.payload.signature 三段式）",
        stdout: "",
        stderr: "Invalid JWT segment count",
      };
    }
    try {
      const header = JSON.parse(base64Decode(parts[0]));
      const payload = JSON.parse(base64Decode(parts[1]));
      const rows = [
        ["算法 (alg)", String(header.alg || "-")],
        ["类型 (typ)", String(header.typ || "JWT")],
        ["签发者 (iss)", String(payload.iss ?? "-")],
        ["主体 (sub)", String(payload.sub ?? "-")],
      ];
      const nowSec = Math.floor(Date.now() / 1000);
      if (typeof payload.iat === "number") {
        rows.push(["签发时间 (iat)", `${payload.iat} (${new Date(payload.iat * 1000).toISOString()})`]);
      }
      if (typeof payload.nbf === "number") {
        rows.push(["生效时间 (nbf)", `${payload.nbf} (${new Date(payload.nbf * 1000).toISOString()})`]);
      }
      if (typeof payload.exp === "number") {
        const expired = payload.exp < nowSec;
        rows.push([
          "过期时间 (exp)",
          `${payload.exp} (${new Date(payload.exp * 1000).toISOString()}) · ${expired ? "已过期" : "有效"}`,
        ]);
      }
      rows.push(["签名段长度", parts[2] ? `${parts[2].length} 字符（离线仅解析，不验签）` : "无签名段"]);

      const formatted = JSON.stringify({ header, payload }, null, 2);
      return {
        ok: true,
        summary: `JWT 解码成功 · alg=${header.alg || "none"}`,
        stdout: formatted,
        stderr: "",
        table: { columns: ["字段", "值"], rows },
        data: { header, payload },
      };
    } catch (err) {
      return {
        ok: false,
        summary: `JWT 解码失败：${err.message}`,
        stdout: "",
        stderr: String(err.message || err),
      };
    }
  },

  timestamp({ input }) {
    const raw = String(input.value ?? "").trim();
    let date;
    if (!raw) {
      date = new Date();
    } else if (/^-?\d+(\.\d+)?$/.test(raw)) {
      const num = Number(raw);
      // Treat 13+ digits (or >= 1e11) as milliseconds, otherwise seconds
      const ms = Math.abs(num) >= 1e11 ? num : num * 1000;
      date = new Date(ms);
    } else {
      const normalized = raw.includes("T") ? raw : raw.replace(" ", "T");
      date = new Date(normalized);
      if (isNaN(date.getTime())) {
        date = new Date(raw);
      }
    }

    if (isNaN(date.getTime())) {
      return {
        ok: false,
        summary: `无法解析时间输入：${raw}`,
        stdout: "",
        stderr: "Invalid date or unix timestamp",
      };
    }

    const ms = date.getTime();
    const sec = Math.floor(ms / 1000);
    const iso = date.toISOString();
    const local = formatLocalDate(date);
    const deltaSec = Math.round((Date.now() - ms) / 1000);
    const rel =
      Math.abs(deltaSec) < 2
        ? "刚刚"
        : deltaSec > 0
          ? `${deltaSec} 秒前`
          : `${-deltaSec} 秒后`;

    return {
      ok: true,
      summary: `${sec} ⇄ ${iso}`,
      stdout: `${sec}\n${ms}\n${iso}\n${local}`,
      stderr: "",
      table: {
        columns: ["表示形式", "值"],
        rows: [
          ["Unix 秒 (s)", String(sec)],
          ["Unix 毫秒 (ms)", String(ms)],
          ["UTC (ISO 8601)", iso],
          ["本地时间", local],
          ["相对当前", rel],
        ],
      },
      data: { seconds: sec, milliseconds: ms, iso, local },
    };
  },

  hashJson({ input }) {
    const mode = String(input.mode || "json-format");
    const content = String(input.content ?? "");

    if (mode === "hash") {
      const bytes = utf8ToBytes(content);
      const sha256 = sha256Hex(content);
      const crc32 = crc32Hex(content);
      const fnv1a = fnv1aHex(content);
      return {
        ok: true,
        summary: `哈希计算完成 · ${bytes.length} 字节`,
        stdout: `SHA-256: ${sha256}\nCRC32:   ${crc32}\nFNV-1a:  ${fnv1a}`,
        stderr: "",
        table: {
          columns: ["算法 / 指标", "结果"],
          rows: [
            ["SHA-256", sha256],
            ["CRC32", crc32],
            ["FNV-1a (32-bit)", fnv1a],
            ["UTF-8 字节数", String(bytes.length)],
            ["字符长度", String(content.length)],
          ],
        },
        data: { sha256, crc32, fnv1a, byteLength: bytes.length },
      };
    }

    try {
      const parsed = JSON.parse(content);
      const stats = analyzeJson(parsed, 1);
      const formatted = mode === "json-minify" ? JSON.stringify(parsed) : JSON.stringify(parsed, null, 2);
      const rootType = Array.isArray(parsed) ? `Array (${parsed.length})` : parsed === null ? "null" : typeof parsed;
      return {
        ok: true,
        summary: `JSON 有效 · 根节点 ${rootType} · 共 ${stats.keys} 个键 · 最大深度 ${stats.maxDepth}`,
        stdout: formatted,
        stderr: "",
        table: {
          columns: ["统计项", "数值"],
          rows: [
            ["根节点类型", rootType],
            ["对象数量", String(stats.objects)],
            ["数组数量", String(stats.arrays)],
            ["键总数", String(stats.keys)],
            ["最大嵌套深度", String(stats.maxDepth)],
            ["输出字节数", String(utf8ToBytes(formatted).length)],
          ],
        },
        data: { stats, formatted },
      };
    } catch (err) {
      return {
        ok: false,
        summary: `JSON 语法错误：${err.message}`,
        stdout: "",
        stderr: String(err.message || err),
      };
    }
  },

  portInspect({ input }) {
    const portFilter = String(input.port || "").trim();
    if (portFilter && !/^\d{1,5}$/.test(portFilter)) {
      return {
        ok: false,
        summary: "端口号必须为 1–65535 的纯数字",
        stdout: "",
        stderr: `Invalid port: ${portFilter}`,
      };
    }

    const rows = [];
    let rawOut = "";
    let ok = true;

    if (kova.os === "windows") {
      const res = kova.exec("netstat", ["-ano", "-p", "TCP"], {
        title: portFilter ? `查询端口 ${portFilter}` : "查询本机监听端口",
        timeoutMs: 10000,
      });
      rawOut = res.stdout || res.stderr;
      ok = res.ok;
      for (const line of String(res.stdout || "").split(/\r?\n/)) {
        const parts = line.trim().split(/\s+/);
        if (parts.length >= 5 && parts[3].toUpperCase() === "LISTENING") {
          const localAddr = parts[1];
          const port = extractPort(localAddr);
          if (!portFilter || port === portFilter) {
            rows.push([parts[0], localAddr, port, parts[4], "-"]);
          }
        }
      }
    } else if (kova.os === "linux") {
      let res = kova.exec("ss", ["-ltnp"], {
        title: portFilter ? `查询端口 ${portFilter}` : "查询本机监听端口",
        timeoutMs: 10000,
      });
      if (res.ok) {
        rawOut = res.stdout;
        for (const line of String(res.stdout || "").split(/\r?\n/).slice(1)) {
          const parts = line.trim().split(/\s+/);
          if (parts.length < 5) continue;
          const localAddr = parts[3];
          const port = extractPort(localAddr);
          if (portFilter && port !== portFilter) continue;
          const procInfo = parts.slice(5).join(" ");
          const pidMatch = procInfo.match(/pid=(\d+)/);
          const nameMatch = procInfo.match(/"([^"]+)"/);
          rows.push(["TCP", localAddr, port, pidMatch ? pidMatch[1] : "-", nameMatch ? nameMatch[1] : "-"]);
        }
      } else {
        const args = portFilter
          ? ["-nP", `-iTCP:${portFilter}`, "-sTCP:LISTEN"]
          : ["-nP", "-iTCP", "-sTCP:LISTEN"];
        res = kova.exec("lsof", args, { title: "查询本机监听端口 (lsof)", timeoutMs: 10000 });
        rawOut = res.stdout || res.stderr;
        parseLsofRows(res.stdout, portFilter, rows);
      }
    } else {
      // macOS
      const args = portFilter
        ? ["-nP", `-iTCP:${portFilter}`, "-sTCP:LISTEN"]
        : ["-nP", "-iTCP", "-sTCP:LISTEN"];
      const res = kova.exec("lsof", args, {
        title: portFilter ? `查询端口 ${portFilter}` : "查询本机监听端口",
        timeoutMs: 10000,
      });
      rawOut = res.stdout || res.stderr;
      // lsof returns exit code 1 when no matching sockets are found
      ok = res.ok || (res.exitCode === 1 && !res.stderr.trim());
      parseLsofRows(res.stdout, portFilter, rows);
    }

    const summary = portFilter
      ? rows.length > 0
        ? `端口 ${portFilter} 被 ${rows.length} 个监听条目占用`
        : `端口 ${portFilter} 当前空闲（未发现 TCP LISTEN）`
      : `当前共检测到 ${rows.length} 个 TCP 监听端口 (${kova.os})`;

    return {
      ok,
      summary,
      stdout: rawOut,
      stderr: "",
      table: {
        columns: ["协议", "本地地址", "端口", "PID", "进程"],
        rows,
      },
      data: { os: kova.os, portFilter: portFilter || null, count: rows.length },
    };
  },

  envCheck({ input }) {
    const profile = String(input.profile || "all");
    const coreTools = [
      { name: "git", cmd: "git", args: ["--version"] },
      { name: "node", cmd: "node", args: ["-v"] },
      { name: "npm", cmd: "npm", args: ["-v"] },
      { name: "rustc", cmd: "rustc", args: ["--version"] },
      { name: "cargo", cmd: "cargo", args: ["--version"] },
      { name: "python3", cmd: kova.os === "windows" ? "python" : "python3", args: ["--version"] },
      { name: "docker", cmd: "docker", args: ["--version"] },
    ];
    const docTools = [
      { name: "pandoc", cmd: "pandoc", args: ["--version"] },
      { name: "typst", cmd: "typst", args: ["--version"] },
      { name: "ffmpeg", cmd: "ffmpeg", args: ["-version"] },
      { name: "soffice", cmd: "soffice", args: ["--version"] },
    ];

    const list =
      profile === "core"
        ? coreTools
        : profile === "docs"
          ? docTools
          : [...coreTools, ...docTools];

    const rows = [];
    let available = 0;
    for (const tool of list) {
      const res = kova.exec(tool.cmd, tool.args, {
        timeoutMs: 3000,
        recordActivity: false,
      });
      if (res.ok) {
        available += 1;
        rows.push([tool.name, "可用", firstLine(res.stdout || res.stderr) || "已安装"]);
      } else {
        rows.push([tool.name, "未检测到", "未安装或不在 PATH 中"]);
      }
    }

    return {
      ok: true,
      summary: `环境体检完成 (${kova.os}/${kova.arch}) · ${available}/${list.length} 项工具可用`,
      stdout: rows.map((r) => `${r[0].padEnd(10)} | ${r[1].padEnd(5)} | ${r[2]}`).join("\n"),
      stderr: "",
      table: {
        columns: ["工具", "状态", "版本 / 信息"],
        rows,
      },
      data: { os: kova.os, arch: kova.arch, available, total: list.length },
    };
  },
};

function parseLsofRows(stdout, portFilter, rows) {
  const lines = String(stdout || "").split(/\r?\n/).slice(1);
  for (const line of lines) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const parts = trimmed.split(/\s+/);
    if (parts.length < 9) continue;
    const proc = parts[0];
    const pid = parts[1];
    const nameField = parts[8];
    const port = extractPort(nameField);
    if (portFilter && port !== portFilter) continue;
    rows.push(["TCP", nameField, port, pid, proc]);
  }
}
