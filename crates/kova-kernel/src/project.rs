use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{KernelError, KernelResult};
use crate::exec::{ExecRequest, ExecutionEngine};
use crate::storage::{ProjectRecord, Storage};

const EXTERNAL_COPY_IGNORED: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".venv",
    "venv",
    "__pycache__",
    ".DS_Store",
    ".idea",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Template domain: "software" | "hardware"
    #[serde(default = "default_template_category")]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_template_icon")]
    pub icon: String,
    pub default_git_init: bool,
}

fn default_template_category() -> String {
    "software".to_string()
}

fn default_template_icon() -> String {
    "folder".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectRequest {
    pub parent_dir: String,
    pub name: String,
    #[serde(default = "default_template_id")]
    pub template_id: String,
    #[serde(default = "default_true")]
    pub git_init: bool,
    #[serde(default = "default_branch")]
    pub default_branch: String,
    #[serde(default)]
    pub initial_commit: bool,
    #[serde(default)]
    pub remote_url: Option<String>,
    /// Optional external template import mode: "local" (local directory) | "git" (remote git repo).
    #[serde(default)]
    pub external_source_kind: Option<String>,
    /// Path (for "local") or Git URL (for "git") when importing an external template.
    #[serde(default)]
    pub external_source: Option<String>,
    /// Optional branch name when `external_source_kind == "git"`.
    #[serde(default)]
    pub external_branch: Option<String>,
}

impl Default for CreateProjectRequest {
    fn default() -> Self {
        Self {
            parent_dir: String::new(),
            name: String::new(),
            template_id: default_template_id(),
            git_init: true,
            default_branch: default_branch(),
            initial_commit: false,
            remote_url: None,
            external_source_kind: None,
            external_source: None,
            external_branch: None,
        }
    }
}

fn default_template_id() -> String {
    "empty".to_string()
}

fn default_true() -> bool {
    true
}

fn default_branch() -> String {
    "main".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneProjectRequest {
    pub url: String,
    pub parent_dir: String,
    #[serde(default)]
    pub folder_name: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub depth: Option<u32>,
}

fn tpl(
    id: &str,
    name: &str,
    description: &str,
    category: &str,
    icon: &str,
    tags: &[&str],
) -> ProjectTemplate {
    ProjectTemplate {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        category: category.into(),
        tags: tags.iter().map(|s| (*s).to_string()).collect(),
        icon: icon.into(),
        default_git_init: true,
    }
}

pub fn list_templates() -> Vec<ProjectTemplate> {
    vec![
        // ---- Software Development Templates (15) ----
        tpl(
            "empty",
            "空白项目",
            "干净的目录与 README.md，适合任意工程自由起步",
            "software",
            "folder",
            &["通用", "空白"],
        ),
        tpl(
            "react-vite-ts",
            "React + TypeScript (Vite)",
            "现代前端工程，包含 Vite 6、React 19、tsconfig 与 index.html",
            "software",
            "globe",
            &["前端", "React", "TypeScript", "Vite"],
        ),
        tpl(
            "vue-vite-ts",
            "Vue 3 + TypeScript (Vite)",
            "Vue 3 单文件组件前端骨架，含 vite.config.ts 与 App.vue",
            "software",
            "globe",
            &["前端", "Vue", "TypeScript", "Vite"],
        ),
        tpl(
            "nextjs-ts",
            "Next.js + TypeScript",
            "App Router 全栈 Web 骨架，含 layout.tsx 与 page.tsx",
            "software",
            "layers",
            &["全栈", "Next.js", "React"],
        ),
        tpl(
            "node-ts",
            "Node.js + TypeScript",
            "后端服务或 CLI 工具骨架，含 package.json、tsconfig 与 src/index.ts",
            "software",
            "terminal",
            &["后端", "Node", "TypeScript"],
        ),
        tpl(
            "rust",
            "Rust 二进制应用",
            "标准 Cargo 单包工程，含 Cargo.toml、src/main.rs 与 .gitignore",
            "software",
            "code",
            &["Rust", "系统编程", "CLI"],
        ),
        tpl(
            "rust-workspace",
            "Rust 多 Crate Workspace",
            "分模块 Workspace 架构，含 crates/core 库与 crates/cli 可执行程序",
            "software",
            "layers",
            &["Rust", "Workspace", "多模块"],
        ),
        tpl(
            "python",
            "Python 通用项目",
            "现代 pyproject.toml 结构，含 src/、tests/ 与标准 .gitignore",
            "software",
            "code",
            &["Python", "脚本", "数据"],
        ),
        tpl(
            "python-fastapi",
            "Python FastAPI 后端",
            "轻量 REST API 服务骨架，含健康检查路由与 requirements.txt",
            "software",
            "server",
            &["Python", "FastAPI", "后端"],
        ),
        tpl(
            "go-service",
            "Go 服务端项目",
            "标准 Go 目录结构，含 go.mod、cmd/server 与 internal/handler",
            "software",
            "server",
            &["Go", "后端", "微服务"],
        ),
        tpl(
            "java-maven",
            "Java Maven 工程",
            "标准 Maven 工程骨架，含 pom.xml 与 src/main/java",
            "software",
            "code",
            &["Java", "Maven"],
        ),
        tpl(
            "spring-boot",
            "Spring Boot 后端服务",
            "Spring Boot 3 + Maven 骨架，含 application.yml 与启动类",
            "software",
            "server",
            &["Java", "Spring Boot", "后端"],
        ),
        tpl(
            "cpp-cmake",
            "C++ / CMake 工程",
            "跨平台现代 C++20 CMake 骨架，含 include/ 与 src/",
            "software",
            "code",
            &["C++", "CMake", "跨平台"],
        ),
        tpl(
            "docker-fullstack",
            "Docker Compose 全栈编排",
            "包含 compose.yaml、API 服务与 Web 静态站点，开箱配合服务面板",
            "software",
            "box",
            &["Docker", "Compose", "全栈"],
        ),
        tpl(
            "docs",
            "文档 / 知识库工程",
            "规范化 docs/ 目录与架构说明文档，开箱自动启用文档转换与 Git Diff",
            "software",
            "file-text",
            &["文档", "Markdown", "知识库"],
        ),
        // ---- Hardware & Embedded Templates (7) ----
        tpl(
            "esp32-pio",
            "ESP32 (PlatformIO)",
            "包含 platformio.ini、src/main.cpp 与 include/config.h",
            "hardware",
            "cpu",
            &["ESP32", "PlatformIO", "Arduino"],
        ),
        tpl(
            "esp32-idf",
            "ESP32 (ESP-IDF CMake)",
            "Espressif 官方 IDF CMake 结构，含 main/main.c 与 sdkconfig.defaults",
            "hardware",
            "cpu",
            &["ESP32", "ESP-IDF", "C"],
        ),
        tpl(
            "stm32-cmake",
            "STM32 HAL / CMake 固件",
            "STM32 裸机/HAL 工程骨架，含 Core/Src、Core/Inc 与链接脚本",
            "hardware",
            "cpu",
            &["STM32", "ARM", "CMake"],
        ),
        tpl(
            "arduino",
            "Arduino Sketch 工程",
            "兼容 Arduino IDE 与 arduino-cli，含主 .ino 文件与 sketch.yaml",
            "hardware",
            "cpu",
            &["Arduino", "MCU", "快速原型"],
        ),
        tpl(
            "rp2040-pico",
            "Raspberry Pi Pico (RP2040)",
            "RP2040 C/C++ Pico SDK 工程骨架，含 CMakeLists.txt 与串口心跳示例",
            "hardware",
            "cpu",
            &["RP2040", "Pico", "C/C++"],
        ),
        tpl(
            "rust-embedded",
            "Rust 嵌入式 (no_std / probe-rs)",
            "Cortex-M no_std 固件模板，含 Embed.toml、memory.x 与 .cargo/config.toml",
            "hardware",
            "cpu",
            &["Rust", "嵌入式", "probe-rs"],
        ),
        tpl(
            "fpga-verilog",
            "FPGA / Verilog HDL 工程",
            "含 rtl/top.v、tb/top_tb.v 测试激励与 Icarus Verilog 仿真 Makefile",
            "hardware",
            "cpu",
            &["FPGA", "Verilog", "数字电路"],
        ),
    ]
}

pub fn create_project(
    storage: &Storage,
    executor: &ExecutionEngine,
    req: CreateProjectRequest,
) -> KernelResult<ProjectRecord> {
    let name = req.name.trim();
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err(KernelError::InvalidInput(
            "项目名称不能为空，且不能包含路径分隔符".into(),
        ));
    }

    let parent = PathBuf::from(req.parent_dir.trim());
    if !parent.is_dir() {
        return Err(KernelError::InvalidInput(format!(
            "父目录不存在：{}",
            parent.display()
        )));
    }

    let target = parent.join(name);
    if target.exists() {
        return Err(KernelError::InvalidInput(format!(
            "目标目录已存在：{}",
            target.display()
        )));
    }

    let ext_kind = req
        .external_source_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    match ext_kind.as_deref() {
        Some("local") => {
            let src_raw = req
                .external_source
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| KernelError::InvalidInput("请选择外部本地模版目录".into()))?;
            let src_dir = PathBuf::from(src_raw);
            if !src_dir.is_dir() {
                return Err(KernelError::NotFound(format!(
                    "外部模版目录不存在：{}",
                    src_dir.display()
                )));
            }
            let canon_src = fs::canonicalize(&src_dir)?;
            let canon_parent = fs::canonicalize(&parent)?;
            let projected_target = canon_parent.join(name);
            if projected_target.starts_with(&canon_src) {
                return Err(KernelError::InvalidInput(
                    "目标目录不能位于外部模版目录内部，避免递归复制".into(),
                ));
            }
            fs::create_dir_all(&target)?;
            if let Err(e) = copy_external_template_dir(&canon_src, &target) {
                let _ = fs::remove_dir_all(&target);
                return Err(e);
            }
        }
        Some("git") => {
            let url = req
                .external_source
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| KernelError::InvalidInput("请输入外部 Git 模版仓库地址".into()))?;
            let mut args = vec!["clone".into(), "--depth".into(), "1".into()];
            if let Some(br) = req
                .external_branch
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.push("--branch".into());
                args.push(br.to_string());
            }
            args.push(url.to_string());
            args.push(target.to_string_lossy().into_owned());

            let out = executor.run(ExecRequest {
                command: "git".into(),
                args,
                cwd: Some(parent.clone()),
                env: Default::default(),
                stdin: None,
                timeout_ms: Some(5 * 60 * 1000),
                project_id: None,
                module_id: None,
                action_id: Some("import-git-template".into()),
                title: Some(format!("引入外部 Git 模版 ({name})")),
                stream: true,
                record_activity: true,
            })?;
            if !out.ok {
                let _ = fs::remove_dir_all(&target);
                let detail = if !out.stderr.trim().is_empty() {
                    out.stderr.trim().to_string()
                } else {
                    out.stdout.trim().to_string()
                };
                return Err(KernelError::Execution(format!("引入外部 Git 模版失败：{detail}")));
            }
            // Strip upstream template `.git` directory so the new project starts clean
            let template_git = target.join(".git");
            if template_git.is_dir() {
                let _ = fs::remove_dir_all(&template_git);
            } else if template_git.is_file() {
                let _ = fs::remove_file(&template_git);
            }
        }
        Some(other) => {
            return Err(KernelError::InvalidInput(format!(
                "不支持的外部模版来源类型 '{other}'（仅支持 local 或 git）"
            )));
        }
        None => {
            fs::create_dir_all(&target)?;
            scaffold_template(&target, name, &req.template_id)?;
        }
    }

    let canonical = fs::canonicalize(&target)?;
    let canonical_str = canonical.to_string_lossy().into_owned();
    let project = storage.upsert_project(&canonical_str, name)?;

    if req.git_init {
        let branch = if req.default_branch.trim().is_empty() {
            "main".to_string()
        } else {
            req.default_branch.trim().to_string()
        };
        let init_out = executor.run(ExecRequest {
            command: "git".into(),
            args: vec!["init".into(), "-b".into(), branch.clone()],
            cwd: Some(canonical.clone()),
            env: Default::default(),
            stdin: None,
            timeout_ms: Some(15_000),
            project_id: Some(project.id.clone()),
            module_id: Some("kova-git".into()),
            action_id: Some("init".into()),
            title: Some(format!("初始化 Git 仓库 ({branch})")),
            stream: false,
            record_activity: true,
        })?;
        if !init_out.ok {
            let _ = executor.run(ExecRequest {
                command: "git".into(),
                args: vec!["init".into()],
                cwd: Some(canonical.clone()),
                env: Default::default(),
                stdin: None,
                timeout_ms: Some(15_000),
                project_id: Some(project.id.clone()),
                module_id: Some("kova-git".into()),
                action_id: Some("init".into()),
                title: Some("初始化 Git 仓库".into()),
                stream: false,
                record_activity: true,
            });
        }

        if let Some(remote) = req
            .remote_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let _ = executor.run(ExecRequest {
                command: "git".into(),
                args: vec![
                    "remote".into(),
                    "add".into(),
                    "origin".into(),
                    remote.to_string(),
                ],
                cwd: Some(canonical.clone()),
                env: Default::default(),
                stdin: None,
                timeout_ms: Some(10_000),
                project_id: Some(project.id.clone()),
                module_id: Some("kova-git".into()),
                action_id: Some("addRemote".into()),
                title: Some("关联远端仓库 origin".into()),
                stream: false,
                record_activity: true,
            });
        }

        if req.initial_commit {
            let _ = executor.run(ExecRequest {
                command: "git".into(),
                args: vec!["add".into(), "-A".into()],
                cwd: Some(canonical.clone()),
                env: Default::default(),
                stdin: None,
                timeout_ms: Some(15_000),
                project_id: Some(project.id.clone()),
                module_id: Some("kova-git".into()),
                action_id: Some("stageAll".into()),
                title: Some("暂存初始文件".into()),
                stream: false,
                record_activity: false,
            });
            let _ = executor.run(ExecRequest {
                command: "git".into(),
                args: vec!["commit".into(), "-m".into(), "Initial commit".into()],
                cwd: Some(canonical.clone()),
                env: Default::default(),
                stdin: None,
                timeout_ms: Some(15_000),
                project_id: Some(project.id.clone()),
                module_id: Some("kova-git".into()),
                action_id: Some("commit".into()),
                title: Some("创建初始提交".into()),
                stream: false,
                record_activity: true,
            });
        }
    }

    Ok(project)
}

fn copy_external_template_dir(src: &Path, dst: &Path) -> KernelResult<()> {
    let entries = fs::read_dir(src)?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if EXTERNAL_COPY_IGNORED.contains(&name.as_str()) {
            continue;
        }
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        let target_path = dst.join(&name);
        if file_type.is_dir() {
            fs::create_dir_all(&target_path)?;
            copy_external_template_dir(&path, &target_path)?;
        } else if file_type.is_file() {
            fs::copy(&path, &target_path)?;
        }
    }
    Ok(())
}

pub fn open_project(storage: &Storage, path: &str) -> KernelResult<ProjectRecord> {
    let raw = PathBuf::from(path.trim());
    if !raw.is_dir() {
        return Err(KernelError::NotFound(format!(
            "目录不存在或不可访问：{}",
            raw.display()
        )));
    }
    let canonical = fs::canonicalize(&raw)?;
    let name = canonical
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Workspace".into());
    let canonical_str = canonical.to_string_lossy().into_owned();
    storage.upsert_project(&canonical_str, &name)
}

pub fn clone_project(
    storage: &Storage,
    executor: &ExecutionEngine,
    req: CloneProjectRequest,
) -> KernelResult<ProjectRecord> {
    let url = req.url.trim();
    if url.is_empty() {
        return Err(KernelError::InvalidInput("请输入 Git 仓库地址".into()));
    }
    let parent = PathBuf::from(req.parent_dir.trim());
    if !parent.is_dir() {
        return Err(KernelError::InvalidInput(format!(
            "保存目录不存在：{}",
            parent.display()
        )));
    }

    let folder = req
        .folder_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| infer_repo_name(url));

    if folder.contains('/') || folder.contains('\\') || folder == "." || folder == ".." {
        return Err(KernelError::InvalidInput("目标目录名不合法".into()));
    }

    let target = parent.join(&folder);
    if target.exists() {
        return Err(KernelError::InvalidInput(format!(
            "目标目录已存在：{}",
            target.display()
        )));
    }

    let mut args = vec!["clone".into(), "--progress".into()];
    if let Some(branch) = req.branch.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--branch".into());
        args.push(branch.to_string());
    }
    if let Some(depth) = req.depth.filter(|&d| d > 0) {
        args.push("--depth".into());
        args.push(depth.to_string());
    }
    args.push(url.to_string());
    args.push(target.to_string_lossy().into_owned());

    let out = executor.run(ExecRequest {
        command: "git".into(),
        args,
        cwd: Some(parent),
        env: Default::default(),
        stdin: None,
        timeout_ms: Some(10 * 60 * 1000),
        project_id: None,
        module_id: Some("kova-git".into()),
        action_id: Some("clone".into()),
        title: Some(format!("克隆仓库 {folder}")),
        stream: true,
        record_activity: true,
    })?;

    if !out.ok {
        let detail = if !out.stderr.trim().is_empty() {
            out.stderr.trim().to_string()
        } else {
            out.stdout.trim().to_string()
        };
        return Err(KernelError::Execution(format!("克隆失败：{detail}")));
    }

    let canonical = fs::canonicalize(&target)?;
    let canonical_str = canonical.to_string_lossy().into_owned();
    storage.upsert_project(&canonical_str, &folder)
}

pub fn infer_repo_name(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let last = trimmed.rsplit(['/', ':']).next().unwrap_or("repository");
    let stripped = last.strip_suffix(".git").unwrap_or(last);
    if stripped.is_empty() {
        "repository".into()
    } else {
        stripped.to_string()
    }
}

fn scaffold_template(root: &Path, name: &str, template_id: &str) -> KernelResult<()> {
    let pkg_name = sanitize_package_name(name);
    let crate_ident = pkg_name.replace('-', "_");

    match template_id {
        // ---------------- Software Templates ----------------
        "react-vite-ts" => {
            fs::write(
                root.join("package.json"),
                format!(
                    "{{\n  \"name\": \"{pkg_name}\",\n  \"version\": \"0.1.0\",\n  \"private\": true,\n  \"type\": \"module\",\n  \"scripts\": {{\n    \"dev\": \"vite\",\n    \"build\": \"tsc -b && vite build\",\n    \"preview\": \"vite preview\"\n  }},\n  \"dependencies\": {{\n    \"react\": \"^19.0.0\",\n    \"react-dom\": \"^19.0.0\"\n  }},\n  \"devDependencies\": {{\n    \"@types/react\": \"^19.0.0\",\n    \"@types/react-dom\": \"^19.0.0\",\n    \"@vitejs/plugin-react\": \"^4.3.4\",\n    \"typescript\": \"^5.7.2\",\n    \"vite\": \"^6.0.0\"\n  }}\n}}\n"
                ),
            )?;
            fs::write(
                root.join("tsconfig.json"),
                "{\n  \"compilerOptions\": {\n    \"target\": \"ES2022\",\n    \"module\": \"ESNext\",\n    \"moduleResolution\": \"bundler\",\n    \"jsx\": \"react-jsx\",\n    \"strict\": true,\n    \"noEmit\": true\n  },\n  \"include\": [\"src\"]\n}\n",
            )?;
            fs::write(
                root.join("vite.config.ts"),
                "import { defineConfig } from \"vite\";\nimport react from \"@vitejs/plugin-react\";\n\nexport default defineConfig({\n  plugins: [react()],\n});\n",
            )?;
            fs::write(
                root.join("index.html"),
                format!(
                    "<!doctype html>\n<html lang=\"zh-CN\">\n  <head>\n    <meta charset=\"UTF-8\" />\n    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n    <title>{name}</title>\n  </head>\n  <body>\n    <div id=\"root\"></div>\n    <script type=\"module\" src=\"/src/main.tsx\"></script>\n  </body>\n</html>\n"
                ),
            )?;
            fs::create_dir_all(root.join("src"))?;
            fs::write(
                root.join("src/main.tsx"),
                "import React from \"react\";\nimport ReactDOM from \"react-dom/client\";\nimport { App } from \"./App\";\n\nReactDOM.createRoot(document.getElementById(\"root\")!).render(\n  <React.StrictMode>\n    <App />\n  </React.StrictMode>\n);\n",
            )?;
            fs::write(
                root.join("src/App.tsx"),
                format!(
                    "import React from \"react\";\n\nexport const App: React.FC = () => (\n  <main style={{{{ padding: 32, fontFamily: \"system-ui\" }}}}>\n    <h1>{name}</h1>\n    <p>React + TypeScript + Vite starter created by Kova.</p>\n  </main>\n);\n"
                ),
            )?;
            fs::write(root.join(".gitignore"), "node_modules/\ndist/\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\n```bash\nnpm install\nnpm run dev\n```\n"))?;
        }
        "vue-vite-ts" => {
            fs::write(
                root.join("package.json"),
                format!(
                    "{{\n  \"name\": \"{pkg_name}\",\n  \"version\": \"0.1.0\",\n  \"private\": true,\n  \"type\": \"module\",\n  \"scripts\": {{\n    \"dev\": \"vite\",\n    \"build\": \"vite build\",\n    \"preview\": \"vite preview\"\n  }},\n  \"dependencies\": {{\n    \"vue\": \"^3.5.0\"\n  }},\n  \"devDependencies\": {{\n    \"@vitejs/plugin-vue\": \"^5.2.0\",\n    \"typescript\": \"^5.7.2\",\n    \"vite\": \"^6.0.0\"\n  }}\n}}\n"
                ),
            )?;
            fs::write(
                root.join("tsconfig.json"),
                "{\n  \"compilerOptions\": {\n    \"target\": \"ES2022\",\n    \"module\": \"ESNext\",\n    \"moduleResolution\": \"bundler\",\n    \"strict\": true,\n    \"noEmit\": true\n  },\n  \"include\": [\"src\"]\n}\n",
            )?;
            fs::write(
                root.join("vite.config.ts"),
                "import { defineConfig } from \"vite\";\nimport vue from \"@vitejs/plugin-vue\";\n\nexport default defineConfig({\n  plugins: [vue()],\n});\n",
            )?;
            fs::write(
                root.join("index.html"),
                format!(
                    "<!doctype html>\n<html lang=\"zh-CN\">\n  <head>\n    <meta charset=\"UTF-8\" />\n    <title>{name}</title>\n  </head>\n  <body>\n    <div id=\"app\"></div>\n    <script type=\"module\" src=\"/src/main.ts\"></script>\n  </body>\n</html>\n"
                ),
            )?;
            fs::create_dir_all(root.join("src"))?;
            fs::write(
                root.join("src/main.ts"),
                "import { createApp } from \"vue\";\nimport App from \"./App.vue\";\n\ncreateApp(App).mount(\"#app\");\n",
            )?;
            fs::write(
                root.join("src/App.vue"),
                format!(
                    "<script setup lang=\"ts\">\nconst title = \"{name}\";\n</script>\n\n<template>\n  <main style=\"padding: 32px; font-family: system-ui\">\n    <h1>{{{{ title }}}}</h1>\n    <p>Vue 3 + TypeScript + Vite starter created by Kova.</p>\n  </main>\n</template>\n"
                ),
            )?;
            fs::write(root.join(".gitignore"), "node_modules/\ndist/\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\n```bash\nnpm install\nnpm run dev\n```\n"))?;
        }
        "nextjs-ts" => {
            fs::write(
                root.join("package.json"),
                format!(
                    "{{\n  \"name\": \"{pkg_name}\",\n  \"version\": \"0.1.0\",\n  \"private\": true,\n  \"scripts\": {{\n    \"dev\": \"next dev\",\n    \"build\": \"next build\",\n    \"start\": \"next start\"\n  }},\n  \"dependencies\": {{\n    \"next\": \"^15.0.0\",\n    \"react\": \"^19.0.0\",\n    \"react-dom\": \"^19.0.0\"\n  }},\n  \"devDependencies\": {{\n    \"@types/node\": \"^22.0.0\",\n    \"@types/react\": \"^19.0.0\",\n    \"typescript\": \"^5.7.2\"\n  }}\n}}\n"
                ),
            )?;
            fs::write(
                root.join("tsconfig.json"),
                "{\n  \"compilerOptions\": {\n    \"target\": \"ES2022\",\n    \"lib\": [\"dom\", \"dom.iterable\", \"esnext\"],\n    \"module\": \"esnext\",\n    \"moduleResolution\": \"bundler\",\n    \"jsx\": \"preserve\",\n    \"strict\": true,\n    \"noEmit\": true\n  },\n  \"include\": [\"next-env.d.ts\", \"**/*.ts\", \"**/*.tsx\"]\n}\n",
            )?;
            fs::write(root.join("next.config.mjs"), "/** @type {import('next').NextConfig} */\nconst nextConfig = {};\nexport default nextConfig;\n")?;
            fs::create_dir_all(root.join("src/app"))?;
            fs::write(
                root.join("src/app/layout.tsx"),
                format!(
                    "import React from \"react\";\n\nexport const metadata = {{ title: \"{name}\" }};\n\nexport default function RootLayout({{ children }}: {{ children: React.ReactNode }}) {{\n  return (\n    <html lang=\"zh-CN\">\n      <body>{{children}}</body>\n    </html>\n  );\n}}\n"
                ),
            )?;
            fs::write(
                root.join("src/app/page.tsx"),
                format!(
                    "export default function HomePage() {{\n  return (\n    <main style={{{{ padding: 32, fontFamily: \"system-ui\" }}}}>\n      <h1>{name}</h1>\n      <p>Next.js App Router starter created by Kova.</p>\n    </main>\n  );\n}}\n"
                ),
            )?;
            fs::write(root.join(".gitignore"), "node_modules/\n.next/\nout/\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
        }
        "node-ts" => {
            fs::write(
                root.join("package.json"),
                format!(
                    "{{\n  \"name\": \"{pkg_name}\",\n  \"version\": \"0.1.0\",\n  \"private\": true,\n  \"type\": \"module\",\n  \"scripts\": {{\n    \"dev\": \"tsx src/index.ts\",\n    \"build\": \"tsc\"\n  }}\n}}\n"
                ),
            )?;
            fs::write(
                root.join("tsconfig.json"),
                "{\n  \"compilerOptions\": {\n    \"target\": \"ES2022\",\n    \"module\": \"ESNext\",\n    \"moduleResolution\": \"bundler\",\n    \"strict\": true,\n    \"outDir\": \"dist\"\n  },\n  \"include\": [\"src\"]\n}\n",
            )?;
            fs::create_dir_all(root.join("src"))?;
            fs::write(
                root.join("src/index.ts"),
                format!("console.log(\"Hello from {name}\");\n"),
            )?;
            fs::write(root.join(".gitignore"), "node_modules/\ndist/\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
        }
        "rust" => {
            fs::write(
                root.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{pkg_name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n"
                ),
            )?;
            fs::create_dir_all(root.join("src"))?;
            fs::write(
                root.join("src/main.rs"),
                format!("fn main() {{\n    println!(\"Hello from {name}!\");\n}}\n"),
            )?;
            fs::write(root.join(".gitignore"), "/target\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
        }
        "rust-workspace" => {
            fs::write(
                root.join("Cargo.toml"),
                "[workspace]\nresolver = \"2\"\nmembers = [\n    \"crates/core\",\n    \"crates/cli\",\n]\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            )?;
            fs::create_dir_all(root.join("crates/core/src"))?;
            fs::create_dir_all(root.join("crates/cli/src"))?;
            fs::write(
                root.join("crates/core/Cargo.toml"),
                format!("[package]\nname = \"{pkg_name}-core\"\nversion.workspace = true\nedition.workspace = true\n"),
            )?;
            fs::write(
                root.join("crates/core/src/lib.rs"),
                format!("pub fn greeting() -> &'static str {{\n    \"Hello from {name} workspace\"\n}}\n"),
            )?;
            fs::write(
                root.join("crates/cli/Cargo.toml"),
                format!(
                    "[package]\nname = \"{pkg_name}-cli\"\nversion.workspace = true\nedition.workspace = true\n\n[dependencies]\n{pkg_name}-core = {{ path = \"../core\" }}\n"
                ),
            )?;
            fs::write(
                root.join("crates/cli/src/main.rs"),
                format!("fn main() {{\n    println!(\"{{}}\", {crate_ident}_core::greeting());\n}}\n"),
            )?;
            fs::write(root.join(".gitignore"), "/target\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\n```bash\ncargo run -p {pkg_name}-cli\n```\n"))?;
        }
        "python" => {
            fs::write(
                root.join("pyproject.toml"),
                format!(
                    "[project]\nname = \"{pkg_name}\"\nversion = \"0.1.0\"\nrequires-python = \">=3.10\"\n"
                ),
            )?;
            fs::create_dir_all(root.join("src"))?;
            fs::create_dir_all(root.join("tests"))?;
            fs::write(
                root.join("main.py"),
                format!("def main():\n    print(\"Hello from {name}\")\n\n\nif __name__ == \"__main__\":\n    main()\n"),
            )?;
            fs::write(
                root.join("tests/test_smoke.py"),
                "def test_smoke():\n    assert 1 + 1 == 2\n",
            )?;
            fs::write(
                root.join(".gitignore"),
                "__pycache__/\n.venv/\n*.pyc\n.DS_Store\n",
            )?;
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
        }
        "python-fastapi" => {
            fs::write(
                root.join("pyproject.toml"),
                format!(
                    "[project]\nname = \"{pkg_name}\"\nversion = \"0.1.0\"\nrequires-python = \">=3.10\"\ndependencies = [\n  \"fastapi>=0.115.0\",\n  \"uvicorn[standard]>=0.32.0\",\n]\n"
                ),
            )?;
            fs::write(root.join("requirements.txt"), "fastapi>=0.115.0\nuvicorn[standard]>=0.32.0\n")?;
            fs::create_dir_all(root.join("app"))?;
            fs::write(
                root.join("app/main.py"),
                format!(
                    "from fastapi import FastAPI\n\napp = FastAPI(title=\"{name}\")\n\n\n@app.get(\"/health\")\ndef health():\n    return {{\"status\": \"ok\", \"service\": \"{name}\"}}\n"
                ),
            )?;
            fs::write(
                root.join(".gitignore"),
                "__pycache__/\n.venv/\n*.pyc\n.DS_Store\n",
            )?;
            fs::write(root.join("README.md"), format!("# {name}\n\n```bash\nuvicorn app.main:app --reload\n```\n"))?;
        }
        "go-service" => {
            fs::write(
                root.join("go.mod"),
                format!("module example.com/{pkg_name}\n\ngo 1.22\n"),
            )?;
            fs::create_dir_all(root.join("cmd/server"))?;
            fs::create_dir_all(root.join("internal/handler"))?;
            fs::write(
                root.join("internal/handler/health.go"),
                format!(
                    "package handler\n\nimport (\n\t\"encoding/json\"\n\t\"net/http\"\n)\n\nfunc Health(w http.ResponseWriter, _ *http.Request) {{\n\tw.Header().Set(\"Content-Type\", \"application/json\")\n\t_ = json.NewEncoder(w).Encode(map[string]string{{\"status\": \"ok\", \"service\": \"{name}\"}})\n}}\n"
                ),
            )?;
            fs::write(
                root.join("cmd/server/main.go"),
                format!(
                    "package main\n\nimport (\n\t\"log\"\n\t\"net/http\"\n\n\t\"example.com/{pkg_name}/internal/handler\"\n)\n\nfunc main() {{\n\tmux := http.NewServeMux()\n\tmux.HandleFunc(\"/health\", handler.Health)\n\tlog.Println(\"listening on :8080\")\n\tlog.Fatal(http.ListenAndServe(\":8080\", mux))\n}}\n"
                ),
            )?;
            fs::write(root.join(".gitignore"), "bin/\n*.exe\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\n```bash\ngo run ./cmd/server\n```\n"))?;
        }
        "java-maven" => {
            fs::write(
                root.join("pom.xml"),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<project xmlns=\"http://maven.apache.org/POM/4.0.0\">\n  <modelVersion>4.0.0</modelVersion>\n  <groupId>com.example</groupId>\n  <artifactId>{pkg_name}</artifactId>\n  <version>0.1.0-SNAPSHOT</version>\n  <properties>\n    <maven.compiler.source>21</maven.compiler.source>\n    <maven.compiler.target>21</maven.compiler.target>\n    <project.build.sourceEncoding>UTF-8</project.build.sourceEncoding>\n  </properties>\n</project>\n"
                ),
            )?;
            fs::create_dir_all(root.join("src/main/java/com/example"))?;
            fs::create_dir_all(root.join("src/test/java/com/example"))?;
            fs::write(
                root.join("src/main/java/com/example/App.java"),
                format!(
                    "package com.example;\n\npublic class App {{\n    public static void main(String[] args) {{\n        System.out.println(\"Hello from {name}!\");\n    }}\n}}\n"
                ),
            )?;
            fs::write(root.join(".gitignore"), "target/\n.idea/\n*.iml\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
        }
        "spring-boot" => {
            fs::write(
                root.join("pom.xml"),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<project xmlns=\"http://maven.apache.org/POM/4.0.0\">\n  <modelVersion>4.0.0</modelVersion>\n  <parent>\n    <groupId>org.springframework.boot</groupId>\n    <artifactId>spring-boot-starter-parent</artifactId>\n    <version>3.4.0</version>\n  </parent>\n  <groupId>com.example</groupId>\n  <artifactId>{pkg_name}</artifactId>\n  <version>0.1.0-SNAPSHOT</version>\n  <properties>\n    <java.version>21</java.version>\n  </properties>\n  <dependencies>\n    <dependency>\n      <groupId>org.springframework.boot</groupId>\n      <artifactId>spring-boot-starter-web</artifactId>\n    </dependency>\n  </dependencies>\n</project>\n"
                ),
            )?;
            fs::create_dir_all(root.join("src/main/java/com/example"))?;
            fs::create_dir_all(root.join("src/main/resources"))?;
            fs::write(
                root.join("src/main/java/com/example/Application.java"),
                "package com.example;\n\nimport org.springframework.boot.SpringApplication;\nimport org.springframework.boot.autoconfigure.SpringBootApplication;\n\n@SpringBootApplication\npublic class Application {\n    public static void main(String[] args) {\n        SpringApplication.run(Application.class, args);\n    }\n}\n",
            )?;
            fs::write(
                root.join("src/main/resources/application.yml"),
                format!("server:\n  port: 8080\nspring:\n  application:\n    name: {pkg_name}\n"),
            )?;
            fs::write(root.join(".gitignore"), "target/\n.idea/\n*.iml\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
        }
        "cpp-cmake" => {
            fs::write(
                root.join("CMakeLists.txt"),
                format!(
                    "cmake_minimum_required(VERSION 3.20)\nproject({crate_ident} VERSION 0.1.0 LANGUAGES CXX)\n\nset(CMAKE_CXX_STANDARD 20)\nset(CMAKE_CXX_STANDARD_REQUIRED ON)\n\nadd_executable({crate_ident} src/main.cpp)\ntarget_include_directories({crate_ident} PRIVATE include)\n"
                ),
            )?;
            fs::create_dir_all(root.join("src"))?;
            fs::create_dir_all(root.join("include"))?;
            fs::write(
                root.join("include/app.hpp"),
                format!("#pragma once\n\ninline constexpr const char* kAppName = \"{name}\";\n"),
            )?;
            fs::write(
                root.join("src/main.cpp"),
                "#include <iostream>\n#include \"app.hpp\"\n\nint main() {\n    std::cout << \"Hello from \" << kAppName << std::endl;\n    return 0;\n}\n",
            )?;
            fs::write(root.join(".gitignore"), "build/\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\n```bash\ncmake -B build && cmake --build build\n```\n"))?;
        }
        "docker-fullstack" => {
            fs::write(
                root.join("compose.yaml"),
                "services:\n  api:\n    build: ./api\n    ports:\n      - \"8080:8080\"\n  web:\n    image: nginx:alpine\n    volumes:\n      - ./web:/usr/share/nginx/html:ro\n    ports:\n      - \"3000:80\"\n    depends_on:\n      - api\n",
            )?;
            fs::create_dir_all(root.join("api"))?;
            fs::create_dir_all(root.join("web"))?;
            fs::write(
                root.join("api/Dockerfile"),
                "FROM node:22-alpine\nWORKDIR /app\nCOPY server.js .\nEXPOSE 8080\nCMD [\"node\", \"server.js\"]\n",
            )?;
            fs::write(
                root.join("api/server.js"),
                format!(
                    "import http from \"node:http\";\n\nconst server = http.createServer((_req, res) => {{\n  res.writeHead(200, {{ \"Content-Type\": \"application/json\" }});\n  res.end(JSON.stringify({{ ok: true, service: \"{name}\" }}));\n}});\nserver.listen(8080, () => console.log(\"API listening on :8080\"));\n"
                ),
            )?;
            fs::write(
                root.join("web/index.html"),
                format!(
                    "<!doctype html>\n<html lang=\"zh-CN\">\n  <head><meta charset=\"UTF-8\"><title>{name}</title></head>\n  <body style=\"font-family: system-ui; padding: 32px\">\n    <h1>{name}</h1>\n    <p>Docker Compose full-stack workspace created by Kova.</p>\n  </body>\n</html>\n"
                ),
            )?;
            fs::write(root.join(".gitignore"), ".env\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\n```bash\ndocker compose up --build\n```\n"))?;
        }
        "docs" => {
            fs::create_dir_all(root.join("docs"))?;
            fs::write(
                root.join("README.md"),
                format!("# {name}\n\n- [总览索引](docs/index.md)\n- [架构设计](docs/architecture.md)\n"),
            )?;
            fs::write(
                root.join("docs/index.md"),
                format!("# {name} 文档中心\n\n在这里编写产品规范、技术文档与方案评审。\n"),
            )?;
            fs::write(
                root.join("docs/architecture.md"),
                "# 架构设计\n\n## 背景\n\n## 核心模块\n",
            )?;
            fs::write(root.join(".gitignore"), ".DS_Store\n")?;
        }

        // ---------------- Hardware & Embedded Templates ----------------
        "esp32-pio" => {
            fs::write(
                root.join("platformio.ini"),
                "[env:esp32dev]\nplatform = espressif32\nboard = esp32dev\nframework = arduino\nmonitor_speed = 115200\n",
            )?;
            fs::create_dir_all(root.join("src"))?;
            fs::create_dir_all(root.join("include"))?;
            fs::write(
                root.join("include/config.h"),
                "#pragma once\n\n#define LED_PIN 2\n#define SERIAL_BAUD 115200\n",
            )?;
            fs::write(
                root.join("src/main.cpp"),
                format!(
                    "#include <Arduino.h>\n#include \"config.h\"\n\nvoid setup() {{\n  Serial.begin(SERIAL_BAUD);\n  pinMode(LED_PIN, OUTPUT);\n  Serial.println(\"Booting {name}...\");\n}}\n\nvoid loop() {{\n  digitalWrite(LED_PIN, !digitalRead(LED_PIN));\n  delay(500);\n}}\n"
                ),
            )?;
            fs::write(root.join(".gitignore"), ".pio/\n.vscode/\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\nESP32 PlatformIO firmware project.\n"))?;
        }
        "esp32-idf" => {
            fs::write(
                root.join("CMakeLists.txt"),
                format!(
                    "cmake_minimum_required(VERSION 3.16)\ninclude($ENV{{IDF_PATH}}/tools/cmake/project.cmake)\nproject({crate_ident})\n"
                ),
            )?;
            fs::write(root.join("sdkconfig.defaults"), "CONFIG_FREERTOS_HZ=1000\n")?;
            fs::create_dir_all(root.join("main"))?;
            fs::write(
                root.join("main/CMakeLists.txt"),
                "idf_component_register(SRCS \"main.c\" INCLUDE_DIRS \".\")\n",
            )?;
            fs::write(
                root.join("main/main.c"),
                format!(
                    "#include <stdio.h>\n#include \"freertos/FreeRTOS.h\"\n#include \"freertos/task.h\"\n\nvoid app_main(void) {{\n    printf(\"Hello from {name} (ESP-IDF)!\\n\");\n    while (1) {{\n        vTaskDelay(pdMS_TO_TICKS(1000));\n    }}\n}}\n"
                ),
            )?;
            fs::write(root.join(".gitignore"), "build/\nsdkconfig\nsdkconfig.old\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\n```bash\nidf.py build flash monitor\n```\n"))?;
        }
        "stm32-cmake" => {
            fs::write(
                root.join("CMakeLists.txt"),
                format!(
                    "cmake_minimum_required(VERSION 3.20)\nproject({crate_ident} C ASM)\n\nset(CMAKE_C_STANDARD 11)\nadd_executable(${{PROJECT_NAME}}.elf Core/Src/main.c)\ntarget_include_directories(${{PROJECT_NAME}}.elf PRIVATE Core/Inc)\n"
                ),
            )?;
            fs::create_dir_all(root.join("Core/Src"))?;
            fs::create_dir_all(root.join("Core/Inc"))?;
            fs::write(
                root.join("Core/Inc/main.h"),
                "#pragma once\n\n#include <stdint.h>\n\nvoid Error_Handler(void);\n",
            )?;
            fs::write(
                root.join("Core/Src/main.c"),
                "#include \"main.h\"\n\nint main(void) {\n    while (1) {\n        /* Main firmware loop */\n    }\n}\n\nvoid Error_Handler(void) {\n    while (1) {}\n}\n",
            )?;
            fs::write(
                root.join("STM32F407_FLASH.ld"),
                "MEMORY\n{\n  RAM (xrw)   : ORIGIN = 0x20000000, LENGTH = 128K\n  FLASH (rx)  : ORIGIN = 0x08000000, LENGTH = 512K\n}\n",
            )?;
            fs::write(root.join(".gitignore"), "build/\n*.elf\n*.bin\n*.hex\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\nSTM32 CMake firmware starter.\n"))?;
        }
        "arduino" => {
            fs::write(
                root.join(format!("{crate_ident}.ino")),
                format!(
                    "void setup() {{\n  Serial.begin(115200);\n  pinMode(LED_BUILTIN, OUTPUT);\n  Serial.println(\"Hello from {name}\");\n}}\n\nvoid loop() {{\n  digitalWrite(LED_BUILTIN, HIGH);\n  delay(500);\n  digitalWrite(LED_BUILTIN, LOW);\n  delay(500);\n}}\n"
                ),
            )?;
            fs::write(
                root.join("sketch.yaml"),
                "default_fqbn: arduino:avr:uno\n",
            )?;
            fs::write(root.join(".gitignore"), "build/\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
        }
        "rp2040-pico" => {
            fs::write(
                root.join("CMakeLists.txt"),
                format!(
                    "cmake_minimum_required(VERSION 3.13)\ninclude($ENV{{PICO_SDK_PATH}}/external/pico_sdk_import.cmake)\nproject({crate_ident} C CXX ASM)\npico_sdk_init()\n\nadd_executable({crate_ident} src/main.c)\ntarget_link_libraries({crate_ident} pico_stdlib)\npico_enable_stdio_usb({crate_ident} 1)\npico_add_extra_outputs({crate_ident})\n"
                ),
            )?;
            fs::create_dir_all(root.join("src"))?;
            fs::write(
                root.join("src/main.c"),
                format!(
                    "#include <stdio.h>\n#include \"pico/stdlib.h\"\n\nint main(void) {{\n    stdio_init_all();\n    while (true) {{\n        printf(\"Heartbeat from {name}\\n\");\n        sleep_ms(1000);\n    }}\n}}\n"
                ),
            )?;
            fs::write(root.join(".gitignore"), "build/\n*.uf2\n*.elf\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
        }
        "rust-embedded" => {
            fs::write(
                root.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{pkg_name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\ncortex-m = \"0.7\"\ncortex-m-rt = \"0.7\"\npanic-halt = \"1.0\"\n"
                ),
            )?;
            fs::create_dir_all(root.join(".cargo"))?;
            fs::create_dir_all(root.join("src"))?;
            fs::write(
                root.join(".cargo/config.toml"),
                "[build]\ntarget = \"thumbv7em-none-eabihf\"\n\n[target.thumbv7em-none-eabihf]\nrunner = \"probe-rs run --chip STM32F407VGTx\"\nrustflags = [\"-C\", \"link-arg=-Tlink.x\"]\n",
            )?;
            fs::write(
                root.join("Embed.toml"),
                "[default.general]\nchip = \"STM32F407VGTx\"\n\n[default.rtt]\nenabled = true\n",
            )?;
            fs::write(
                root.join("memory.x"),
                "MEMORY\n{\n  FLASH : ORIGIN = 0x08000000, LENGTH = 512K\n  RAM   : ORIGIN = 0x20000000, LENGTH = 128K\n}\n",
            )?;
            fs::write(
                root.join("src/main.rs"),
                "#![no_std]\n#![no_main]\n\nuse cortex_m_rt::entry;\nuse panic_halt as _;\n\n#[entry]\nfn main() -> ! {\n    loop {\n        cortex_m::asm::nop();\n    }\n}\n",
            )?;
            fs::write(root.join(".gitignore"), "/target\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
        }
        "fpga-verilog" => {
            fs::create_dir_all(root.join("rtl"))?;
            fs::create_dir_all(root.join("tb"))?;
            fs::write(
                root.join("rtl/top.v"),
                "module top (\n    input  wire clk,\n    input  wire rst_n,\n    output reg  led\n);\n    reg [23:0] counter;\n    always @(posedge clk or negedge rst_n) begin\n        if (!rst_n) begin\n            counter <= 24'd0;\n            led     <= 1'b0;\n        end else begin\n            counter <= counter + 24'd1;\n            if (counter == 24'd0) led <= ~led;\n        end\n    end\nendmodule\n",
            )?;
            fs::write(
                root.join("tb/top_tb.v"),
                "`timescale 1ns/1ps\nmodule top_tb;\n    reg clk = 0;\n    reg rst_n = 0;\n    wire led;\n    top dut(.clk(clk), .rst_n(rst_n), .led(led));\n    always #5 clk = ~clk;\n    initial begin\n        #20 rst_n = 1;\n        #200 $finish;\n    end\nendmodule\n",
            )?;
            fs::write(
                root.join("Makefile"),
                "sim:\n\tiverilog -o sim.vvp rtl/top.v tb/top_tb.v && vvp sim.vvp\n\nclean:\n\trm -f sim.vvp *.vcd\n",
            )?;
            fs::write(root.join(".gitignore"), "*.vvp\n*.vcd\nbuild/\n.DS_Store\n")?;
            fs::write(root.join("README.md"), format!("# {name}\n\nFPGA / Verilog HDL starter.\n"))?;
        }

        // ---------------- Default Empty ----------------
        _ => {
            fs::write(root.join("README.md"), format!("# {name}\n"))?;
            fs::write(root.join(".gitignore"), ".DS_Store\n")?;
        }
    }
    Ok(())
}

fn sanitize_package_name(raw: &str) -> String {
    let s: String = raw
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = s.trim_matches('-');
    if trimmed.is_empty() {
        "kova-project".into()
    } else {
        trimmed.to_string()
    }
}
