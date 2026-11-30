// Kova Fullstack Orchestrator & Multi-Language Diagnostics (L2 QuickJS Module)
// Strictly read-only discovery (never executes workspace scripts or binaries during discovery).

"use strict";

function safeJsonParse(raw, fallback) {
  try {
    return JSON.parse(raw);
  } catch (_) {
    return fallback;
  }
}

function readRelFile(relPath) {
  const res = safeJsonParse(KovaHost.readFile(relPath), {});
  return res.ok ? res.content : null;
}

function listRelDir(relPath) {
  const res = safeJsonParse(KovaHost.listDir(relPath || "."), {});
  if (!res.ok) return { entries: [], files: [], dirs: [] };
  return {
    entries: res.entries || [],
    files: res.files || res.entries || [],
    dirs: res.dirs || [],
  };
}

function joinRel(base, name) {
  if (!base || base === ".") return name;
  return base + "/" + name;
}

function stripQuotes(s) {
  const t = (s || "").trim();
  if ((t.startsWith('"') && t.endsWith('"')) || (t.startsWith("'") && t.endsWith("'"))) {
    return t.slice(1, -1);
  }
  return t;
}

function extractPortFromMapping(raw) {
  const cleaned = stripQuotes(String(raw || "")).split("/")[0];
  const parts = cleaned.split(":");
  if (parts.length === 1) {
    const p = parseInt(parts[0], 10);
    return Number.isFinite(p) && p > 0 && p <= 65535 ? p : null;
  }
  // e.g. "8080:80" or "127.0.0.1:8080:80"
  const hostCandidate = parts.length >= 3 ? parts[1] : parts[0];
  const p = parseInt(hostCandidate, 10);
  return Number.isFinite(p) && p > 0 && p <= 65535 ? p : null;
}

// Lightweight indentation-aware YAML parser specialized for compose.yaml / .kova.yaml
function parseComposeYaml(text, filePath) {
  const lines = text.split(/\r?\n/);
  const services = [];
  let inServices = false;
  let servicesIndent = -1;
  let current = null;
  let serviceIndent = -1;
  let section = null;
  let sectionIndent = -1;

  for (let i = 0; i < lines.length; i++) {
    const rawLine = lines[i];
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const indent = rawLine.search(/\S/);

    if (!inServices) {
      if (trimmed === "services:" || trimmed.startsWith("services:")) {
        inServices = true;
        servicesIndent = indent;
      }
      continue;
    }

    if (indent <= servicesIndent && !trimmed.startsWith("-")) {
      inServices = false;
      current = null;
      section = null;
      continue;
    }

    // Service definition key (first indentation level inside `services:`)
    if (serviceIndent === -1 || indent === serviceIndent) {
      if (trimmed.endsWith(":") && !trimmed.startsWith("-")) {
        serviceIndent = indent;
        const svcName = trimmed.slice(0, -1).trim();
        current = {
          name: svcName,
          file: filePath,
          image: null,
          build: null,
          ports: [],
          dependsOn: [],
          healthcheck: null,
          envKeys: [],
        };
        services.push(current);
        section = null;
        sectionIndent = -1;
        continue;
      }
    }

    if (!current) continue;

    if (indent <= serviceIndent) {
      continue;
    }

    // Direct property of service
    if (sectionIndent === -1 || indent <= sectionIndent) {
      section = null;
      sectionIndent = -1;
      const colonIdx = trimmed.indexOf(":");
      if (colonIdx > 0 && !trimmed.startsWith("-")) {
        const key = trimmed.slice(0, colonIdx).trim();
        const val = trimmed.slice(colonIdx + 1).trim();
        if (key === "image" && val) {
          current.image = stripQuotes(val);
        } else if (key === "build") {
          current.build = val ? stripQuotes(val) : ".";
          if (!val) {
            section = "build";
            sectionIndent = indent;
          }
        } else if (key === "ports" || key === "depends_on" || key === "healthcheck" || key === "environment") {
          section = key;
          sectionIndent = indent;
          if (key === "healthcheck") {
            current.healthcheck = { test: null, interval: null, timeout: null, retries: null };
          }
        }
        continue;
      }
    }

    // Sub-items of active section
    if (section === "ports") {
      if (trimmed.startsWith("-")) {
        const item = trimmed.slice(1).trim();
        const port = extractPortFromMapping(item);
        if (port !== null && current.ports.indexOf(port) === -1) {
          current.ports.push(port);
        }
      } else if (trimmed.startsWith("published:")) {
        const port = parseInt(stripQuotes(trimmed.slice("published:".length)), 10);
        if (Number.isFinite(port) && current.ports.indexOf(port) === -1) {
          current.ports.push(port);
        }
      }
    } else if (section === "depends_on") {
      if (trimmed.startsWith("-")) {
        const depName = stripQuotes(trimmed.slice(1).trim());
        if (depName) {
          current.dependsOn.push({ service: depName, condition: "started" });
        }
      } else if (trimmed.endsWith(":")) {
        const depName = stripQuotes(trimmed.slice(0, -1).trim());
        if (depName && depName !== "condition") {
          current.dependsOn.push({ service: depName, condition: "started" });
        }
      } else if (trimmed.startsWith("condition:") && current.dependsOn.length > 0) {
        const cond = stripQuotes(trimmed.slice("condition:".length));
        const mapped =
          cond === "service_healthy"
            ? "ready"
            : cond === "service_completed_successfully"
            ? "completed"
            : "started";
        current.dependsOn[current.dependsOn.length - 1].condition = mapped;
      }
    } else if (section === "healthcheck" && current.healthcheck) {
      const cIdx = trimmed.indexOf(":");
      if (cIdx > 0) {
        const hk = trimmed.slice(0, cIdx).trim();
        const hv = stripQuotes(trimmed.slice(cIdx + 1).trim());
        if (hk === "test") current.healthcheck.test = hv;
        else if (hk === "interval") current.healthcheck.interval = hv;
        else if (hk === "timeout") current.healthcheck.timeout = hv;
        else if (hk === "retries") current.healthcheck.retries = parseInt(hv, 10) || null;
      }
    } else if (section === "environment") {
      // Security rule: ONLY capture env key names, NEVER secret values!
      if (trimmed.startsWith("-")) {
        const item = stripQuotes(trimmed.slice(1).trim());
        const eq = item.indexOf("=");
        const key = (eq >= 0 ? item.slice(0, eq) : item).trim();
        if (key && current.envKeys.indexOf(key) === -1) current.envKeys.push(key);
      } else {
        const cIdx = trimmed.indexOf(":");
        if (cIdx > 0) {
          const key = stripQuotes(trimmed.slice(0, cIdx).trim());
          if (key && current.envKeys.indexOf(key) === -1) current.envKeys.push(key);
        }
      }
    }
  }

  return services;
}

function parseKovaBlueprint(text, filePath) {
  const lines = text.split(/\r?\n/);
  const edges = [];
  const probes = {};
  let section = null;
  let currentEdge = null;
  let currentProbeSvc = null;

  for (let i = 0; i < lines.length; i++) {
    const raw = lines[i];
    const trimmed = raw.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const indent = raw.search(/\S/);

    if (indent === 0) {
      if (trimmed.startsWith("dependencies:") || trimmed.startsWith("edges:")) {
        section = "edges";
      } else if (trimmed.startsWith("probes:") || trimmed.startsWith("healthProbes:")) {
        section = "probes";
      } else {
        section = null;
      }
      currentEdge = null;
      currentProbeSvc = null;
      continue;
    }

    if (section === "edges") {
      if (trimmed.startsWith("-")) {
        currentEdge = { from: null, to: null, condition: "ready" };
        edges.push(currentEdge);
        const rest = trimmed.slice(1).trim();
        if (rest.includes(":")) {
          const idx = rest.indexOf(":");
          const k = rest.slice(0, idx).trim();
          const v = stripQuotes(rest.slice(idx + 1).trim());
          if (k === "from" || k === "to" || k === "condition") currentEdge[k] = v;
        }
      } else if (currentEdge && trimmed.includes(":")) {
        const idx = trimmed.indexOf(":");
        const k = trimmed.slice(0, idx).trim();
        const v = stripQuotes(trimmed.slice(idx + 1).trim());
        if (k === "from" || k === "to" || k === "condition") currentEdge[k] = v;
      }
    } else if (section === "probes") {
      if (indent === 2 && trimmed.endsWith(":")) {
        currentProbeSvc = trimmed.slice(0, -1).trim();
        probes[currentProbeSvc] = {};
      } else if (currentProbeSvc && trimmed.includes(":")) {
        const idx = trimmed.indexOf(":");
        const k = trimmed.slice(0, idx).trim();
        const v = stripQuotes(trimmed.slice(idx + 1).trim());
        probes[currentProbeSvc][k] = v;
      }
    }
  }

  return {
    found: true,
    applied: false,
    path: filePath,
    edges: edges.filter((e) => e.from && e.to),
    probes: probes,
  };
}

function inferNodePort(scriptCmd) {
  if (!scriptCmd) return [];
  const m = scriptCmd.match(/(?:--port|-p|PORT=)\s*(\d{2,5})/i);
  if (m) {
    const p = parseInt(m[1], 10);
    if (p > 0 && p <= 65535) return [p];
  }
  if (/\bvite\b/i.test(scriptCmd)) return [5173];
  if (/\bnext\b/i.test(scriptCmd)) return [3000];
  if (/\bnuxt\b/i.test(scriptCmd)) return [3000];
  return [];
}

function sanitizeId(raw) {
  return String(raw || "svc")
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "") || "svc";
}

function scanDirectory(relDir, acc) {
  const listing = listRelDir(relDir);
  const files = listing.files;
  const fileSet = {};
  for (let i = 0; i < files.length; i++) fileSet[files[i]] = true;

  // 1. Docker Compose
  const composeNames = ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"];
  let foundCompose = false;
  for (let i = 0; i < composeNames.length; i++) {
    const cname = composeNames[i];
    if (fileSet[cname]) {
      foundCompose = true;
      const cpath = joinRel(relDir, cname);
      const raw = readRelFile(cpath);
      if (raw !== null) {
        const parsed = parseComposeYaml(raw, cpath);
        acc.stacks.push({ kind: "docker-compose", path: cpath, serviceCount: parsed.length });
        for (let j = 0; j < parsed.length; j++) {
          const svc = parsed[j];
          const svcId = "compose-" + sanitizeId(svc.name);
          const deps = svc.dependsOn.map((d) => ({
            from: "compose-" + sanitizeId(d.service),
            to: svcId,
            condition: d.condition,
          }));
          let probe = null;
          if (svc.healthcheck && svc.healthcheck.test) {
            probe = { kind: "containerHealth", containerIdOrName: svc.name };
          } else if (svc.ports.length > 0) {
            probe = { kind: "tcp", host: "127.0.0.1", port: svc.ports[0], timeoutMs: 2000 };
          }
          acc.services.push({
            id: svcId,
            name: svc.name + " (Docker Compose)",
            runtimeKind: "docker",
            source: cpath,
            image: svc.image,
            build: svc.build,
            exe: "docker",
            args: ["compose", "-f", cpath, "up", "--no-deps", svc.name],
            cwd: relDir === "." ? null : relDir,
            ports: svc.ports,
            dependencies: deps,
            healthProbe: probe,
            envKeys: svc.envKeys,
          });
        }
      }
      break;
    }
  }

  // Dockerfile only (no compose): expose build task ONLY, NEVER fabricate Compose topology!
  if (!foundCompose && fileSet["Dockerfile"]) {
    const dfPath = joinRel(relDir, "Dockerfile");
    acc.stacks.push({ kind: "dockerfile-only", path: dfPath });
    acc.tasks.push({
      id: "docker-build-" + sanitizeId(relDir === "." ? "root" : relDir),
      name: "Build Docker image (" + dfPath + ")",
      kind: "docker-build",
      exe: "docker",
      args: ["build", "-f", dfPath, "."],
    });
  }

  // 2. Node / Frontend
  if (fileSet["package.json"]) {
    const ppath = joinRel(relDir, "package.json");
    const raw = readRelFile(ppath);
    const pkg = safeJsonParse(raw || "{}", {});
    const lockfiles = [];
    const lockCandidates = [
      { file: "pnpm-lock.yaml", pm: "pnpm" },
      { file: "yarn.lock", pm: "yarn" },
      { file: "bun.lockb", pm: "bun" },
      { file: "bun.lock", pm: "bun" },
      { file: "package-lock.json", pm: "npm" },
    ];
    let detectedPm = "npm";
    for (let i = 0; i < lockCandidates.length; i++) {
      if (fileSet[lockCandidates[i].file]) {
        lockfiles.push(lockCandidates[i].file);
        if (lockfiles.length === 1) detectedPm = lockCandidates[i].pm;
      }
    }

    if (lockfiles.length > 1) {
      acc.lockfileConflicts.push({
        dir: relDir,
        lockfiles: lockfiles,
        pendingConfirmation: true,
        message: "Multiple Node lockfiles detected (" + lockfiles.join(", ") + "); confirm preferred package manager.",
      });
    }

    const scripts = pkg.scripts && typeof pkg.scripts === "object" ? pkg.scripts : {};
    const scriptNames = Object.keys(scripts);
    acc.stacks.push({
      kind: "node",
      path: ppath,
      name: pkg.name || relDir,
      packageManager: detectedPm,
      lockfiles: lockfiles,
      scripts: scriptNames,
    });

    const devScript = scripts.dev ? "dev" : scripts.start ? "start" : scripts.serve ? "serve" : null;
    if (devScript) {
      const svcId = "node-" + sanitizeId(pkg.name || (relDir === "." ? "app" : relDir));
      const ports = inferNodePort(scripts[devScript]);
      const args = detectedPm === "npm" ? ["run", devScript] : [devScript];
      acc.services.push({
        id: svcId,
        name: (pkg.name || "Node App") + " (" + detectedPm + " " + devScript + ")",
        runtimeKind: "native",
        source: ppath,
        exe: detectedPm,
        args: args,
        cwd: relDir === "." ? null : relDir,
        ports: ports,
        dependencies: [],
        healthProbe:
          ports.length > 0
            ? { kind: "tcp", host: "127.0.0.1", port: ports[0], timeoutMs: 2000 }
            : null,
      });
    }
  }

  // 3. Rust (Cargo.toml)
  if (fileSet["Cargo.toml"]) {
    const cpath = joinRel(relDir, "Cargo.toml");
    const raw = readRelFile(cpath) || "";
    const nameMatch = raw.match(/^\s*name\s*=\s*"([^"]+)"/m);
    const isWorkspace = /\[workspace\]/.test(raw);
    const pkgName = nameMatch ? nameMatch[1] : relDir === "." ? "rust-app" : relDir;
    acc.stacks.push({
      kind: "rust",
      path: cpath,
      name: pkgName,
      workspace: isWorkspace,
    });
    if (!isWorkspace || /\[package\]/.test(raw)) {
      const hasWeb = /\b(axum|actix-web|rocket|warp|hyper|poem)\b/.test(raw);
      acc.services.push({
        id: "rust-" + sanitizeId(pkgName),
        name: pkgName + " (cargo run)",
        runtimeKind: "native",
        source: cpath,
        exe: "cargo",
        args: ["run"],
        cwd: relDir === "." ? null : relDir,
        ports: hasWeb ? [8080] : [],
        dependencies: [],
        healthProbe: hasWeb
          ? { kind: "tcp", host: "127.0.0.1", port: 8080, timeoutMs: 2000 }
          : null,
      });
    }
  }

  // 4. Python (pyproject.toml / requirements.txt)
  if (fileSet["pyproject.toml"] || fileSet["requirements.txt"]) {
    const ppath = fileSet["pyproject.toml"]
      ? joinRel(relDir, "pyproject.toml")
      : joinRel(relDir, "requirements.txt");
    const raw = readRelFile(ppath) || "";
    let envTool = "python3";
    if (fileSet["uv.lock"] || /\[tool\.uv\]/.test(raw)) envTool = "uv";
    else if (fileSet["poetry.lock"] || /\[tool\.poetry\]/.test(raw)) envTool = "poetry";
    else if (listing.dirs.indexOf(".venv") !== -1 || listing.dirs.indexOf("venv") !== -1) envTool = "venv";

    const frameworks = [];
    if (/fastapi/i.test(raw)) frameworks.push("fastapi");
    if (/uvicorn/i.test(raw)) frameworks.push("uvicorn");
    if (/django/i.test(raw)) frameworks.push("django");
    if (/flask/i.test(raw)) frameworks.push("flask");

    const nameMatch = raw.match(/^\s*name\s*=\s*"([^"]+)"/m);
    const pyName = nameMatch ? nameMatch[1] : relDir === "." ? "python-app" : relDir;

    acc.stacks.push({
      kind: "python",
      path: ppath,
      name: pyName,
      envTool: envTool,
      frameworks: frameworks,
    });

    if (frameworks.length > 0) {
      let exe = envTool === "uv" ? "uv" : envTool === "poetry" ? "poetry" : "python3";
      let args = [];
      let port = 8000;
      if (frameworks.indexOf("django") !== -1) {
        args = envTool === "uv" || envTool === "poetry"
          ? ["run", "python", "manage.py", "runserver", "127.0.0.1:8000"]
          : ["manage.py", "runserver", "127.0.0.1:8000"];
      } else if (frameworks.indexOf("fastapi") !== -1 || frameworks.indexOf("uvicorn") !== -1) {
        args = envTool === "uv" || envTool === "poetry"
          ? ["run", "uvicorn", "main:app", "--host", "127.0.0.1", "--port", "8000"]
          : ["-m", "uvicorn", "main:app", "--host", "127.0.0.1", "--port", "8000"];
      } else {
        port = 5000;
        args = envTool === "uv" || envTool === "poetry"
          ? ["run", "flask", "run", "--port", "5000"]
          : ["-m", "flask", "run", "--port", "5000"];
      }
      acc.services.push({
        id: "py-" + sanitizeId(pyName),
        name: pyName + " (" + frameworks.join("/") + ")",
        runtimeKind: "native",
        source: ppath,
        exe: exe,
        args: args,
        cwd: relDir === "." ? null : relDir,
        ports: [port],
        dependencies: [],
        healthProbe: { kind: "tcp", host: "127.0.0.1", port: port, timeoutMs: 2000 },
      });
    }
  }

  // 5. Go (go.mod)
  if (fileSet["go.mod"]) {
    const gpath = joinRel(relDir, "go.mod");
    const raw = readRelFile(gpath) || "";
    const modMatch = raw.match(/^\s*module\s+(\S+)/m);
    const modName = modMatch ? modMatch[1].split("/").pop() : "go-service";
    acc.stacks.push({ kind: "go", path: gpath, module: modMatch ? modMatch[1] : modName });
    acc.services.push({
      id: "go-" + sanitizeId(modName),
      name: modName + " (go run)",
      runtimeKind: "native",
      source: gpath,
      exe: "go",
      args: ["run", "."],
      cwd: relDir === "." ? null : relDir,
      ports: [8080],
      dependencies: [],
      healthProbe: { kind: "tcp", host: "127.0.0.1", port: 8080, timeoutMs: 2000 },
    });
  }

  // 6. Java (pom.xml / build.gradle / build.gradle.kts)
  if (fileSet["pom.xml"] || fileSet["build.gradle"] || fileSet["build.gradle.kts"]) {
    const isMaven = !!fileSet["pom.xml"];
    const jfile = isMaven
      ? "pom.xml"
      : fileSet["build.gradle.kts"]
      ? "build.gradle.kts"
      : "build.gradle";
    const jpath = joinRel(relDir, jfile);
    acc.stacks.push({ kind: "java", buildTool: isMaven ? "maven" : "gradle", path: jpath });
    acc.services.push({
      id: "java-" + sanitizeId(relDir === "." ? "service" : relDir),
      name: "Java Service (" + (isMaven ? "Maven" : "Gradle") + ")",
      runtimeKind: "native",
      source: jpath,
      exe: isMaven ? "mvn" : "gradle",
      args: isMaven ? ["spring-boot:run"] : ["bootRun"],
      cwd: relDir === "." ? null : relDir,
      ports: [8080],
      dependencies: [],
      healthProbe: { kind: "tcp", host: "127.0.0.1", port: 8080, timeoutMs: 2000 },
    });
  }

  // 7. Optional Team Blueprint (.kova.yaml / .kova.yml) at root
  if (relDir === "." && (fileSet[".kova.yaml"] || fileSet[".kova.yml"])) {
    const bfile = fileSet[".kova.yaml"] ? ".kova.yaml" : ".kova.yml";
    const raw = readRelFile(bfile);
    if (raw !== null) {
      acc.blueprint = parseKovaBlueprint(raw, bfile);
    }
  }
}

function discoverWorkspaceStack(applyBlueprint) {
  const acc = {
    stacks: [],
    services: [],
    tasks: [],
    lockfileConflicts: [],
    blueprint: { found: false, applied: false, edges: [], probes: {} },
    readOnlyVerified: true,
  };

  scanDirectory(".", acc);

  // Also inspect immediate child service directories (skipping build/vendor folders)
  const skipDirs = {
    ".git": true,
    node_modules: true,
    target: true,
    dist: true,
    build: true,
    ".venv": true,
    venv: true,
    ".next": true,
  };
  const rootListing = listRelDir(".");
  for (let i = 0; i < rootListing.dirs.length; i++) {
    const d = rootListing.dirs[i];
    if (skipDirs[d] || d.startsWith(".")) continue;
    scanDirectory(d, acc);
  }

  // Merge .kova.yaml ONLY when explicitly adopted (`applyBlueprint === true`), never overriding native commands.
  if (acc.blueprint.found && applyBlueprint) {
    acc.blueprint.applied = true;
    const byId = {};
    for (let i = 0; i < acc.services.length; i++) {
      byId[acc.services[i].id] = acc.services[i];
    }
    for (let i = 0; i < acc.blueprint.edges.length; i++) {
      const edge = acc.blueprint.edges[i];
      if (byId[edge.to]) {
        const exists = byId[edge.to].dependencies.some(
          (d) => d.from === edge.from && d.to === edge.to
        );
        if (!exists) {
          byId[edge.to].dependencies.push({
            from: edge.from,
            to: edge.to,
            condition: edge.condition || "ready",
          });
          byId[edge.to].blueprintMerged = true;
        }
      }
    }
    const probeKeys = Object.keys(acc.blueprint.probes || {});
    for (let i = 0; i < probeKeys.length; i++) {
      const svcId = probeKeys[i];
      const pcfg = acc.blueprint.probes[svcId];
      if (byId[svcId] && pcfg) {
        if (pcfg.url) {
          byId[svcId].healthProbe = {
            kind: "http",
            url: pcfg.url,
            expectedStatus: parseInt(pcfg.expectedStatus || "200", 10) || 200,
            timeoutMs: parseInt(pcfg.timeoutMs || "2000", 10) || 2000,
          };
          byId[svcId].blueprintMerged = true;
        } else if (pcfg.port) {
          byId[svcId].healthProbe = {
            kind: "tcp",
            host: pcfg.host || "127.0.0.1",
            port: parseInt(pcfg.port, 10),
            timeoutMs: parseInt(pcfg.timeoutMs || "2000", 10) || 2000,
          };
          byId[svcId].blueprintMerged = true;
        }
      }
    }
  }

  return acc;
}

function buildPortRemediation(port, owner, serviceName) {
  const pidText = owner && owner.pid ? "pid=" + owner.pid : "unknown PID";
  const procText = owner && owner.processName ? owner.processName : "unknown process";
  const containerText = owner && owner.containerId ? " [container: " + owner.containerId + "]" : "";
  const plans = [
    {
      id: "rem-fullstack-release-port-" + port,
      tier: "r1",
      risk: "mutate",
      title: "Release occupied TCP port " + port,
      description:
        "Port " +
        port +
        (serviceName ? " required by `" + serviceName + "`" : "") +
        " is occupied by " +
        pidText +
        " (" +
        procText +
        ")" +
        containerText +
        ".",
      previewCommand: owner && owner.pid ? "kill -TERM -" + owner.pid : null,
      affectedResources: ["port:" + port],
      action: { kind: "killPortOwner", port: port },
      verifyAction: { kind: "checkPortFree", port: port },
    },
    {
      id: "rem-fullstack-alt-port-" + port,
      tier: "r1",
      risk: "read",
      title: "Reassign service to alternative port " + (port + 1),
      description:
        "If " +
        procText +
        " (" +
        pidText +
        ") should remain running, configure the service to bind port " +
        (port + 1) +
        " instead.",
      previewCommand: null,
      affectedResources: ["port:" + port, "port:" + (port + 1)],
      action: {
        kind: "manualGuide",
        instructions: "Update PORT=" + (port + 1) + " in service env or compose port mapping.",
      },
      verifyAction: { kind: "none" },
    },
  ];
  return plans;
}

globalThis.discoverStack = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const result = discoverWorkspaceStack(!!params.applyBlueprint);
  KovaHost.log(
    "info",
    "discovered " + result.stacks.length + " stacks and " + result.services.length + " service candidates"
  );
  return result;
};

globalThis.registerServices = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const wsInfo = safeJsonParse(KovaHost.workspaceInfo(), {});
  const rootPath = wsInfo.rootPath || "";
  const discovery = discoverWorkspaceStack(!!params.applyBlueprint);
  const filterIds = Array.isArray(params.serviceIds) ? params.serviceIds : null;

  const registered = [];
  const conflicts = [];
  const topoNodes = [];
  const topoEdges = [];

  for (let i = 0; i < discovery.services.length; i++) {
    const svc = discovery.services[i];
    if (filterIds && filterIds.indexOf(svc.id) === -1) continue;

    // Pre-flight port inspection
    let hasConflict = false;
    for (let p = 0; p < (svc.ports || []).length; p++) {
      const port = svc.ports[p];
      const check = safeJsonParse(KovaHost.checkPort(port), {});
      if (check.occupied) {
        hasConflict = true;
        const plans = buildPortRemediation(port, check.owner, svc.name);
        KovaHost.emitDiagnosticEx(
          JSON.stringify({
            severity: "error",
            source: "service:" + svc.id,
            summary: "Port " + port + " conflict for service `" + svc.name + "`",
            snippet: JSON.stringify(check.owner),
            remediations: plans,
          })
        );
        conflicts.push({
          serviceId: svc.id,
          port: port,
          owner: check.owner,
          remediations: plans,
        });
      }
    }

    const cwd = svc.cwd && rootPath ? rootPath + "/" + svc.cwd : rootPath || null;
    const spec = {
      id: svc.id,
      name: svc.name,
      scope: ctx.scope || { kind: "global" },
      exe: svc.exe,
      args: svc.args || [],
      cwd: cwd,
      env: {},
      secretRefs: [],
      ports: svc.ports || [],
      dependencies: svc.dependencies || [],
      healthProbe: svc.healthProbe || null,
      autoRestart: false,
      stopTimeoutMs: 5000,
    };

    const regRes = safeJsonParse(KovaHost.registerService(JSON.stringify(spec)), {});
    registered.push({
      id: svc.id,
      runtimeKind: svc.runtimeKind,
      registered: !!regRes.ok,
      error: regRes.error || null,
      status: regRes.status || null,
    });

    topoNodes.push({
      id: svc.id,
      label: svc.name,
      kind: svc.runtimeKind,
      status: hasConflict ? "port-conflict" : regRes.ok ? "registered" : "error",
    });

    for (let d = 0; d < (svc.dependencies || []).length; d++) {
      const dep = svc.dependencies[d];
      topoEdges.push({
        from: dep.from,
        to: dep.to,
        label: dep.condition,
        status: "declared",
      });
    }
  }

  return {
    registered: registered,
    portConflicts: conflicts,
    topology: {
      kind: "topologyGraph",
      title: "Hybrid Fullstack Service DAG",
      nodes: topoNodes,
      edges: topoEdges,
    },
  };
};

globalThis.checkPorts = function (ctx) {
  const params = (ctx && ctx.params) || {};
  let ports = Array.isArray(params.ports) ? params.ports : [];
  const portServiceMap = {};

  if (ports.length === 0) {
    const discovery = discoverWorkspaceStack(false);
    for (let i = 0; i < discovery.services.length; i++) {
      const svc = discovery.services[i];
      for (let j = 0; j < (svc.ports || []).length; j++) {
        const p = svc.ports[j];
        if (ports.indexOf(p) === -1) ports.push(p);
        portServiceMap[p] = svc.name;
      }
    }
  }

  const rows = [];
  const conflicts = [];
  for (let i = 0; i < ports.length; i++) {
    const port = Number(ports[i]);
    const check = safeJsonParse(KovaHost.checkPort(port), {});
    const owner = check.owner || null;
    rows.push([
      port,
      portServiceMap[port] || "-",
      check.occupied ? "occupied" : "free",
      owner && owner.pid ? owner.pid : null,
      owner && owner.processName ? owner.processName : null,
      owner && owner.containerId ? owner.containerId : null,
    ]);
    if (check.occupied) {
      const plans = buildPortRemediation(port, owner, portServiceMap[port]);
      KovaHost.emitDiagnosticEx(
        JSON.stringify({
          severity: "error",
          source: "kova-fullstack:port-guard",
          summary: "Port " + port + " is occupied by " + ((owner && owner.processName) || "listener"),
          snippet: JSON.stringify(owner),
          remediations: plans,
        })
      );
      conflicts.push({ port: port, owner: owner, remediations: plans });
    }
  }

  return {
    checkedPorts: ports,
    conflicts: conflicts,
    table: {
      kind: "dataTable",
      title: "Local TCP Port Guard",
      page: {
        columns: [
          { name: "port", dataType: "int", nullable: false },
          { name: "service", dataType: "text", nullable: false },
          { name: "status", dataType: "text", nullable: false },
          { name: "pid", dataType: "int", nullable: true },
          { name: "process", dataType: "text", nullable: true },
          { name: "container", dataType: "text", nullable: true },
        ],
        rows: rows,
        nextCursor: null,
        totalHint: rows.length,
        truncated: false,
      },
      sortable: true,
      filterable: true,
    },
  };
};

globalThis.diagnoseOutput = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const text = String(params.text || "");
  const source = String(params.source || "kova-fullstack:diagnose");
  const upstreamSvc = params.upstreamServiceId || null;

  const extracted = [];
  const seen = {};

  function pushDiag(severity, summary, snippet, filePath, line, col, remediations) {
    const key = [summary, filePath || "", line || ""].join("|");
    if (seen[key]) {
      seen[key].occurrences += 1;
      return;
    }
    const rems = remediations.slice();
    if (filePath) {
      rems.push({
        id: "rem-r3-ide-" + sanitizeId(filePath) + "-" + (line || 1),
        tier: "r3",
        risk: "read",
        title: "Open " + filePath + (line ? ":" + line : "") + " in IDE",
        description: "Jump to exact source location or hand off compact diagnostic context via MCP.",
        previewCommand: "open " + filePath + (line ? ":" + line : "") + (col ? ":" + col : ""),
        affectedResources: ["file:" + filePath],
        action: {
          kind: "openInIde",
          filePath: filePath,
          line: line || null,
          col: col || null,
        },
        verifyAction: { kind: "none" },
      });
    }
    if (upstreamSvc) {
      rems.push({
        id: "rem-r1-start-" + sanitizeId(upstreamSvc),
        tier: "r1",
        risk: "mutate",
        title: "Start upstream dependency `" + upstreamSvc + "`",
        description: "Ensure upstream service is running and passes readiness probe.",
        previewCommand: "kova service up " + upstreamSvc,
        affectedResources: ["service:" + upstreamSvc],
        action: { kind: "startService", serviceId: upstreamSvc },
        verifyAction: { kind: "probeService", serviceId: upstreamSvc },
      });
    }

    const res = safeJsonParse(
      KovaHost.emitDiagnosticEx(
        JSON.stringify({
          severity: severity,
          source: source,
          summary: summary,
          snippet: snippet,
          filePath: filePath || null,
          line: line || null,
          col: col || null,
          remediations: rems,
        })
      ),
      {}
    );
    const entry = {
      summary: summary,
      filePath: filePath || null,
      line: line || null,
      col: col || null,
      occurrences: 1,
      diagnostic: res.diagnostic || null,
      remediations: rems,
    };
    seen[key] = entry;
    extracted.push(entry);
  }

  let m;
  // 1. Rust compiler errors
  const rustRe = /error\[(E\d{4})\]: ([^\n]+)(?:\r?\n\s*-->\s*([^:\n]+):(\d+):(\d+))?/g;
  while ((m = rustRe.exec(text)) !== null) {
    pushDiag(
      "error",
      "Rust " + m[1] + ": " + m[2].trim(),
      m[0],
      m[3] || null,
      m[4] ? parseInt(m[4], 10) : null,
      m[5] ? parseInt(m[5], 10) : null,
      [
        {
          id: "rem-r2-clippy-" + m[1],
          tier: "r2",
          risk: "mutate",
          title: "Run cargo clippy --fix",
          description: "Apply deterministic Rust compiler/clippy suggestions.",
          previewCommand: "cargo clippy --fix --allow-dirty",
          affectedResources: m[3] ? ["file:" + m[3]] : [],
          action: { kind: "moduleInvoke", moduleId: "kova-fullstack", action: "autofix_lint", input: { tool: "clippy" } },
          verifyAction: { kind: "none" },
        },
      ]
    );
  }

  // 2. TypeScript compiler errors (`src/app.ts(12,5): error TS2322: ...` or `src/app.ts:12:5 - error TS2322: ...`)
  const tsRe = /([^\s(:\n]+\.tsx?)(?:\((\d+),(\d+)\)|:(\d+):(\d+))\s*[:-]\s*error\s+(TS\d+):\s*([^\n]+)/g;
  while ((m = tsRe.exec(text)) !== null) {
    const line = parseInt(m[2] || m[4], 10);
    const col = parseInt(m[3] || m[5], 10);
    pushDiag(
      "error",
      "TypeScript " + m[6] + ": " + m[7].trim(),
      m[0],
      m[1],
      line,
      col,
      [
        {
          id: "rem-r2-eslint-" + m[6],
          tier: "r2",
          risk: "mutate",
          title: "Run ESLint --fix",
          description: "Apply deterministic TypeScript/ESLint autofixes.",
          previewCommand: "npx eslint --fix " + m[1],
          affectedResources: ["file:" + m[1]],
          action: { kind: "moduleInvoke", moduleId: "kova-fullstack", action: "autofix_lint", input: { tool: "eslint" } },
          verifyAction: { kind: "none" },
        },
      ]
    );
  }

  // 3. Python Tracebacks (multi-line)
  const pyRe = /File "([^"]+)", line (\d+)(?:, in ([^\n]+))?\r?\n(?:[^\n]*\r?\n)?\s*([A-Za-z_][A-Za-z0-9_]*(?:Error|Exception):[^\n]*)/g;
  while ((m = pyRe.exec(text)) !== null) {
    const errMsg = m[4].trim();
    const rems = [];
    if (/ModuleNotFoundError/.test(errMsg)) {
      rems.push({
        id: "rem-r1-uv-sync",
        tier: "r1",
        risk: "mutate",
        title: "Sync Python dependencies (uv sync)",
        description: "Install missing Python dependencies declared in pyproject.toml.",
        previewCommand: "uv sync",
        affectedResources: ["env:python"],
        action: { kind: "moduleInvoke", moduleId: "kova-fullstack", action: "sync_deps", input: { ecosystem: "python" } },
        verifyAction: { kind: "none" },
      });
    } else {
      rems.push({
        id: "rem-r2-ruff-fix",
        tier: "r2",
        risk: "mutate",
        title: "Run ruff check --fix",
        description: "Run official Python Ruff deterministic autofix.",
        previewCommand: "ruff check --fix .",
        affectedResources: ["file:" + m[1]],
        action: { kind: "moduleInvoke", moduleId: "kova-fullstack", action: "autofix_lint", input: { tool: "ruff" } },
        verifyAction: { kind: "none" },
      });
    }
    pushDiag("error", "Python " + errMsg, m[0], m[1], parseInt(m[2], 10), null, rems);
  }

  // 4. Node missing module
  const nodeModRe = /Cannot find (?:module|package) '([^']+)'/g;
  while ((m = nodeModRe.exec(text)) !== null) {
    pushDiag("error", "Node missing module `" + m[1] + "`", m[0], null, null, null, [
      {
        id: "rem-r1-node-install",
        tier: "r1",
        risk: "mutate",
        title: "Install Node dependencies",
        description: "Run project package manager install to restore missing package `" + m[1] + "`.",
        previewCommand: "pnpm install",
        affectedResources: ["env:node"],
        action: { kind: "moduleInvoke", moduleId: "kova-fullstack", action: "sync_deps", input: { ecosystem: "node" } },
        verifyAction: { kind: "none" },
      },
    ]);
  }

  // 5. Go panic
  const goRe = /panic:\s*([^\n]+)(?:[\s\S]{0,400}?([^\s:\n]+\.go):(\d+))?/g;
  while ((m = goRe.exec(text)) !== null) {
    pushDiag(
      "error",
      "Go panic: " + m[1].trim(),
      m[0].slice(0, 300),
      m[2] || null,
      m[3] ? parseInt(m[3], 10) : null,
      null,
      []
    );
  }

  // 6. Java exception (requires Java thread header, package-qualified exception, or `at pkg.Cls(File.java:N)`)
  const javaRe = /(?:Exception in thread "[^"]+"\s+([a-zA-Z0-9_.]+(?:Exception|Error)[^\n]*)|([a-z][a-z0-9_]*\.[a-zA-Z0-9_.]*(?:Exception|Error)[^\n]*))(?:\r?\n\s*at\s+[^(]+\(([^:)]+):(\d+)\))?/g;
  while ((m = javaRe.exec(text)) !== null) {
    const msg = (m[1] || m[2] || "").trim();
    pushDiag(
      "error",
      "Java " + msg,
      m[0],
      m[3] || null,
      m[4] ? parseInt(m[4], 10) : null,
      null,
      []
    );
  }

  // 7. Port conflict EADDRINUSE
  const portRe = /(?:EADDRINUSE|address already in use)[^\n]*?:(\d{2,5})/gi;
  while ((m = portRe.exec(text)) !== null) {
    const port = parseInt(m[1], 10);
    const check = safeJsonParse(KovaHost.checkPort(port), {});
    pushDiag(
      "error",
      "Port " + port + " already in use",
      m[0],
      null,
      null,
      null,
      buildPortRemediation(port, check.owner || null, null)
    );
  }

  // 8. Docker non-zero exit
  const dockerRe = /([a-zA-Z0-9_.-]+)\s+exited with code ([1-9]\d*)/g;
  while ((m = dockerRe.exec(text)) !== null) {
    pushDiag("error", "Docker container `" + m[1] + "` exited with code " + m[2], m[0], null, null, null, [
      {
        id: "rem-r1-docker-logs-" + sanitizeId(m[1]),
        tier: "r1",
        risk: "read",
        title: "Inspect Docker container logs for `" + m[1] + "`",
        description: "Check container startup stderr and healthcheck output.",
        previewCommand: "docker compose logs --tail=50 " + m[1],
        affectedResources: ["container:" + m[1]],
        action: { kind: "execCommand", exe: "docker", args: ["compose", "logs", "--tail=50", m[1]], cwd: null },
        verifyAction: { kind: "none" },
      },
    ]);
  }

  return {
    matchedCount: extracted.length,
    diagnostics: extracted,
  };
};

globalThis.syncDeps = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const eco = params.ecosystem || "auto";
  const discovery = discoverWorkspaceStack(false);

  let exe = null;
  let args = [];
  for (let i = 0; i < discovery.stacks.length; i++) {
    const st = discovery.stacks[i];
    if ((eco === "auto" || eco === "node") && st.kind === "node") {
      exe = st.packageManager || "npm";
      args = ["install"];
      break;
    }
    if ((eco === "auto" || eco === "python") && st.kind === "python") {
      if (st.envTool === "uv") {
        exe = "uv";
        args = ["sync"];
      } else if (st.envTool === "poetry") {
        exe = "poetry";
        args = ["install"];
      } else {
        exe = "python3";
        args = ["-m", "pip", "install", "-r", "requirements.txt"];
      }
      break;
    }
    if ((eco === "auto" || eco === "rust") && st.kind === "rust") {
      exe = "cargo";
      args = ["fetch"];
      break;
    }
  }

  if (!exe) {
    return { ok: false, error: "No matching dependency manifest detected in workspace" };
  }

  const probe = safeJsonParse(KovaHost.probeTool(exe), {});
  if (probe.status && !probe.status.available) {
    return {
      ok: false,
      missingTool: exe,
      remediation: probe.status.installRemediation,
    };
  }

  const execRes = safeJsonParse(KovaHost.exec(exe, JSON.stringify(args)), {});
  return {
    ok: !!execRes.ok,
    command: exe + " " + args.join(" "),
    exitCode: execRes.exitCode,
    stdout: execRes.stdout || "",
    stderr: execRes.stderr || "",
  };
};

globalThis.autofixLint = function (ctx) {
  const params = (ctx && ctx.params) || {};
  let tool = params.tool || "auto";
  if (tool === "auto") {
    const discovery = discoverWorkspaceStack(false);
    for (let i = 0; i < discovery.stacks.length; i++) {
      if (discovery.stacks[i].kind === "python") { tool = "ruff"; break; }
      if (discovery.stacks[i].kind === "node") { tool = "eslint"; break; }
      if (discovery.stacks[i].kind === "rust") { tool = "clippy"; break; }
    }
  }

  let exe = null;
  let args = [];
  if (tool === "ruff") {
    exe = "ruff";
    args = ["check", "--fix", "."];
  } else if (tool === "eslint") {
    exe = "npx";
    args = ["eslint", "--fix", "."];
  } else if (tool === "clippy") {
    exe = "cargo";
    args = ["clippy", "--fix", "--allow-dirty"];
  } else {
    return { ok: false, error: "Unsupported autofix tool: " + tool };
  }

  const probe = safeJsonParse(KovaHost.probeTool(exe), {});
  if (probe.status && !probe.status.available) {
    return {
      ok: false,
      missingTool: exe,
      remediation: probe.status.installRemediation,
    };
  }

  const execRes = safeJsonParse(KovaHost.exec(exe, JSON.stringify(args)), {});
  return {
    ok: !!execRes.ok,
    tool: tool,
    command: exe + " " + args.join(" "),
    exitCode: execRes.exitCode,
    stdout: execRes.stdout || "",
    stderr: execRes.stderr || "",
  };
};

globalThis.probeToolchains = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const tools = Array.isArray(params.tools) && params.tools.length > 0
    ? params.tools
    : ["docker", "node", "pnpm", "npm", "python3", "uv", "cargo", "go", "java"];
  const results = [];
  for (let i = 0; i < tools.length; i++) {
    const res = safeJsonParse(KovaHost.probeTool(String(tools[i])), {});
    if (res.status) results.push(res.status);
  }
  return { toolchains: results };
};
