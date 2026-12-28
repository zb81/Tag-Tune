# 能力驱动查询来源架构 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把歌曲信息查询、歌词查询和网易云认证整理成能力驱动的 Provider 架构，使以后新增查询来源主要只需增加 provider 适配模块和注册条目。

**Architecture:** 新建 `src/sources/` 统一模型、错误、Provider trait 和 `SourceRegistry`，现有 `musicbrainz.rs` / `netease.rs` / `lrclib.rs` 保留为协议客户端；新建 `src/auth/` 由应用级 `AuthManager` 统一持有会话和二维码登录任务；`app.rs` 逐步改为通过注册表和通用组件驱动两个查询栏及弹窗。

**Tech Stack:** Rust 2024, GPUI 0.3, GPUI Kit 1.1, ureq 2.12, serde/serde_json, 现有 headless GPUI 测试。

**Spec:** `docs/superpowers/specs/2026-12-28-provider-architecture-design.md`

## Global Constraints

- 单二进制 crate，不新增重量级依赖；保持 `#![forbid(unsafe_code)]`。
- 保留现有界面布局、交互行为和稳定元素 ID（`lookup-source-*`、`lyrics-source-*`、`candidates-*`、`lyric-*` 等）。
- 歌曲信息来源顺序 MusicBrainz → 网易云；歌词来源顺序 LRCLIB → 网易云，默认歌词来源 LRCLIB。
- 设置文件旧值 `musicbrainz` / `netease` / `lrclib` 必须继续可读；来源校验按用途能力判断，无效值回退对应用途默认来源。
- Provider 是阻塞式网络接口，在 `cx.background_executor()` 中执行；不要传递 `Window` / `Context` / `App` 到后台任务。
- `SourceError.detail` 和认证错误不得包含 token、签名、完整签名 URL、cookie、私钥。
- 认证状态只返回语义枚举，界面文字由 `Texts` 按当前语言动态生成。
- 大型渲染区域继续拆成小函数并使用 `#[inline(never)]`，避免 Windows 调试构建栈溢出；循环中的每个 `Label` 必须显式设置唯一 `.id(...)`。
- 测试不访问真实网络；每步运行 `cargo test` 必须通过后再提交。

## Review Focus

- `settings.json` 中来源 ID 存在但用途能力不匹配（如 `lookup_source = "lrclib"`、`lyrics_source = "musicbrainz"`）或完全未知时，应回退到该用途默认来源并保存修正后的值。
- 会话在预校验后被服务端判定 `LoginRequired` 时，应清除用户 token、持久化、丢弃本次结果并只打开一次二维码登录；`NotAuthorized` 只报错且保留会话。
- 切换界面语言时，已打开的认证状态文字和二维码弹窗文字应随界面语言更新；错误详情不能泄露敏感信息。
- Provider 收到其他来源的候选 payload 或对不支持的能力发起调用时，应返回 `InvalidCandidate` / `Unsupported` 而不是 panic。
- 通用来源栏、多候选项弹窗、长歌词预览以及歌曲栏和歌词栏同时显示网易云登录控件时，调试构建不能栈溢出或产生重复 a11y Label ID。

---

### Task 1: 统一来源模型与错误类型

**Files:**
- Create: `src/sources/mod.rs`, `src/sources/model.rs`, `src/sources/error.rs`
- Modify: `src/main.rs`, `src/musicbrainz.rs`, `src/lrclib.rs`, `src/app.rs`, `src/i18n.rs`

**Interfaces:**
- Produces（`src/sources/model.rs`）：
  - `pub struct SourceId(pub String);`，实现 `new(impl Into<String>)`, `as_str()`, `Display`, `Clone`, `Debug`, `PartialEq`, `Eq`, `Hash`, `Serialize`, `Deserialize`（`#[serde(transparent)]`）
  - `pub enum SourceIcon { Badge(&'static str) }`
  - `pub struct SourceCapabilities { metadata, lyrics, metadata_paging, metadata_thumbnails, metadata_resolution, lyrics_download: bool }`
  - `pub enum AuthKind { QrLogin }`
  - `pub struct SourceDescriptor { id: SourceId, icon: SourceIcon, order: u16, capabilities: SourceCapabilities, auth: Option<AuthKind> }`
  - `pub struct LookupOutcome`（从 `musicbrainz.rs` 迁入，字段保持原样）
  - `pub struct MetadataCandidate { source: SourceId, outcome: LookupOutcome, payload: Arc<dyn Any + Send + Sync> }`（`Clone`，手写 `Debug` 忽略 payload）
  - `pub struct LyricCandidate { source: SourceId, id: String, title, artist, album: String, duration_secs: Option<f64>, instrumental: bool, plain_lyrics: Option<String>, synced_lyrics: Option<String> }` 及 `lyrics()`, `has_synced_lyrics()`, `has_lyrics()`
  - `pub struct MetadataQuery { title, artist, album: String }`, `pub struct PageRequest { page: usize, page_size: u32 }`, `pub struct MetadataSearchPage { candidates: Vec<MetadataCandidate>, total: usize, page: usize, page_size: u32 }`, `pub struct LyricQuery { title, artist, album: String }`
- Produces（`src/sources/error.rs`）：
  - `pub enum SourceErrorKind { MissingConfig, LoginRequired, NotAuthorized, RateLimited, Http(u16), Network, InvalidResponse, NoMatch, InvalidQuery, InvalidCandidate, Unsupported, Other }`
  - `pub struct SourceError { pub source: SourceId, pub kind: SourceErrorKind, pub detail: String }`；构造函数 `new(source, kind)`、`with_detail(source, kind, detail)`
- 兼容导出：`musicbrainz.rs` 用 `pub use crate::sources::model::LookupOutcome;`；`lrclib.rs` 用 `pub use crate::sources::model::LyricCandidate;` 并在 `parse_candidates` 中设置 `source = SourceId::new("lrclib")`、`id` 转字符串。

- [ ] **Step 1: 写失败测试**

在 `src/sources/model.rs` 的 `#[cfg(test)]` 中测试：
- `SourceId::new("lrclib")` 序列化为 `"lrclib"`，反序列化旧值 `"musicbrainz"` / `"netease"` 成功。
- `LyricCandidate` 优先返回 `synced_lyrics`，没有时回退 `plain_lyrics`，instrumental 和空白歌词返回 `None`。
- `SourceError::with_detail` 保留 source/kind/detail。

更新 `lrclib.rs` 现有断言：`id` 从整数改为字符串（如 `synced.id == "101"`）；更新 `app.rs` 测试中人为构造的候选 ID（`42` → `"42"`）。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test sources::model`
Expected: 编译失败，`sources` 模块或新类型不存在。

- [ ] **Step 3: 实现模型、错误和兼容导出**

实现上述类型并迁移 `LookupOutcome` / `LyricCandidate` 结构；`src/main.rs` 增加 `mod sources;`。`i18n.rs` 中 `NeteaseError` 相关代码暂不改，留到后续任务。

- [ ] **Step 4: 运行全部测试**

Run: `cargo test`
Expected: 全部通过（仅原有测试断言按 id 字符串调整）。

- [ ] **Step 5: 提交**

```bash
git add src/sources src/main.rs src/musicbrainz.rs src/lrclib.rs src/app.rs
git commit -m "refactor: add unified source models and errors"
```

---

### Task 2: Provider trait、上下文与注册表

**Files:**
- Create: `src/sources/provider.rs`, `src/sources/registry.rs`
- Modify: `src/sources/mod.rs`

**Interfaces:**
- Produces（`provider.rs`）：
  - `pub struct AuthSnapshot { pub configured: bool, pub app_id: String, pub private_key: String, pub device_id: String, pub access_token: String, pub user_session: bool, pub expires_at_ms: u64 }`（`Default + Clone + Debug + PartialEq + Eq`）
  - `pub struct ProviderContext { pub auth: AuthSnapshot }`（`Default + Clone + Debug`）
  - `pub trait MetadataProvider: Send + Sync { fn descriptor(&self) -> &SourceDescriptor; fn validate(&self, ctx: &ProviderContext, query: &MetadataQuery) -> Result<(), SourceError>; fn search(&self, ctx: &ProviderContext, query: &MetadataQuery, page: &PageRequest) -> Result<MetadataSearchPage, SourceError>; fn thumbnail(&self, ctx: &ProviderContext, candidate: &MetadataCandidate) -> Option<Vec<u8>>; fn resolve(&self, ctx: &ProviderContext, candidate: &MetadataCandidate) -> Result<LookupOutcome, SourceError>; }`
  - `pub trait LyricProvider: Send + Sync { fn descriptor(&self) -> &SourceDescriptor; fn validate(&self, ctx: &ProviderContext, query: &LyricQuery) -> Result<(), SourceError>; fn search(&self, ctx: &ProviderContext, query: &LyricQuery) -> Result<Vec<LyricCandidate>, SourceError>; }`
- Produces（`registry.rs`）：
  - `pub struct SourceEntry { pub descriptor: SourceDescriptor, pub metadata: Option<Arc<dyn MetadataProvider>>, pub lyrics: Option<Arc<dyn LyricProvider>> }`
  - `pub struct SourceRegistry { entries: Vec<SourceEntry> }`
  - 方法：`new(entries)`, `builtin()`, `metadata_sources() -> Vec<&SourceDescriptor>`, `lyric_sources() -> Vec<&SourceDescriptor>`, `metadata(&SourceId) -> Option<&dyn MetadataProvider>`, `lyrics(&SourceId) -> Option<&dyn LyricProvider>`, `default_metadata() -> SourceId`, `default_lyrics() -> SourceId`, `resolve_metadata_source(&SourceId) -> SourceId`, `resolve_lyrics_source(&SourceId) -> SourceId`, `contains(&SourceId) -> bool`
  - 排序：按 `descriptor.order` 升序；默认元数据 `musicbrainz`，默认歌词 `lrclib`；`resolve_*` 在 ID 不存在或不支持该用途时返回对应默认值。

- [ ] **Step 1: 写失败测试**

在 `registry.rs` 测试中用两个假 Provider（只实现 descriptor + 空能力）构造注册表，断言：
- `metadata_sources()` / `lyric_sources()` 按 order 排序且只包含具备对应能力的来源。
- 查询不存在来源或不支持该用途的来源时返回 `None`。
- `resolve_metadata_source("lrclib") == SourceId::new("musicbrainz")`，`resolve_lyrics_source("musicbrainz") == SourceId::new("lrclib")`，有效 ID 原样返回。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test sources::registry`
Expected: 编译失败或测试失败。

- [ ] **Step 3: 实现 provider/registry 并接入 mod.rs**

`SourceRegistry::builtin()` 本任务先返回空注册表或只含后续任务将补齐的占位入口；在 Task 3-5 每完成一个适配器后加入注册。Task 6 完成全部内置来源和默认值测试。

- [ ] **Step 4: 运行测试**

Run: `cargo test sources::`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add src/sources
git commit -m "refactor: add provider traits and source registry"
```

---

### Task 3: LRCLIB Provider 适配器

**Files:**
- Create: `src/sources/lrclib.rs`
- Modify: `src/sources/mod.rs`, `src/sources/registry.rs`

**Interfaces:**
- Produces: `pub struct LrclibProvider;` 实现 `LyricProvider`
  - `descriptor`: id `lrclib`, icon `Badge("LRC")`, order `0`, capabilities `lyrics = true, lyrics_download = true`，其余 false，auth `None`
  - `validate`: title 为空返回 `SourceErrorKind::InvalidQuery`
  - `search`: 调 `crate::lrclib::search`，将 `LrclibError` 映射为 `EmptyQuery -> InvalidQuery`, `Http(code) -> Http(code)`, `Network(detail) -> Network`, `InvalidResponse(detail) -> InvalidResponse`；返回统一 `LyricCandidate` 列表（source 已由 lrclib 解析层设置为 `lrclib`）
- 错误映射辅助函数 `fn map_lrclib_error(source: &SourceId, err: LrclibError) -> SourceError` 供测试直接调用。

- [ ] **Step 1: 写失败测试**

测试：
- `LrclibProvider.descriptor()` 能力与排序正确；`validate` 对空标题返回 `InvalidQuery`、有效标题返回 `Ok(())`。
- `map_lrclib_error` 对 `Http(500)` 返回 `SourceErrorKind::Http(500)`，`Network("x")` 返回 `Network` 且 detail 为 "x"，`InvalidResponse("bad")` 返回 `InvalidResponse`。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test sources::lrclib`
Expected: 编译失败或测试失败。

- [ ] **Step 3: 实现适配器并注册到 `builtin()`**

在 `SourceRegistry::builtin()` 加入 `lrclib` 的 `LyricProvider` 条目。

- [ ] **Step 4: 运行测试**

Run: `cargo test sources::lrclib && cargo test`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add src/sources
git commit -m "refactor: add lrclib lyric provider adapter"
```

---

### Task 4: MusicBrainz Provider 适配器

**Files:**
- Create: `src/sources/musicbrainz.rs`
- Modify: `src/sources/mod.rs`, `src/sources/registry.rs`

**Interfaces:**
- Produces: `pub struct MusicBrainzProvider;` 实现 `MetadataProvider`
  - `descriptor`: id `musicbrainz`, icon `Badge("MB")`, order `0`, capabilities `metadata = true, metadata_paging = true, metadata_thumbnails = true, metadata_resolution = true`，auth `None`
  - 私有 payload：`struct MusicBrainzPayload { release_id: String }`
  - `validate`: title 或 artist 为空返回 `InvalidQuery`
  - `search`: 调用 `crate::musicbrainz::search(title, artist, offset, limit)`，`offset = page * page_size`，把每个 `LookupCandidate` 转为 `MetadataCandidate`（source `musicbrainz`, payload `release_id`），保留 `total`
  - `resolve`: 从 payload downcast `MusicBrainzPayload`，错误类型返回 `InvalidCandidate`；调用 `musicbrainz::resolve_candidate`
  - `thumbnail`: payload downcast 成功则调用 `musicbrainz::fetch_thumbnail`，否则 `None`
  - `fn map_musicbrainz_error(source, message: String) -> SourceError`：按现有文案映射 `rate limit`/HTTP 429 → `RateLimited`，`Network error` → `Network`，`Unexpected` → `InvalidResponse`，`No ` 开头匹配失败 → `NoMatch`，其余 `Other`（detail 保留消息）。

- [ ] **Step 1: 写失败测试**

测试：
- `descriptor` 能力/排序正确；`validate` 缺 title 或缺 artist 返回 `InvalidQuery`。
- `map_musicbrainz_error` 覆盖 rate limit、network、no match、invalid response。
- `resolve` 传入空 payload（如 `Arc::new(())`）返回 `SourceErrorKind::InvalidCandidate`。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test sources::musicbrainz`
Expected: 编译失败或测试失败。

- [ ] **Step 3: 实现适配器并注册到 `builtin()`**

- [ ] **Step 4: 运行测试**

Run: `cargo test sources::musicbrainz && cargo test`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add src/sources
git commit -m "refactor: add musicbrainz metadata provider adapter"
```

---

### Task 5: 网易云 Metadata / Lyric Provider 适配器

**Files:**
- Create: `src/sources/netease.rs`
- Modify: `src/sources/mod.rs`, `src/sources/registry.rs`, `src/netease.rs`

**Interfaces:**
- Produces: `pub struct NeteaseProvider;` 同时实现 `MetadataProvider` 和 `LyricProvider`
  - `descriptor`: id `netease`, icon `Badge("NE")`, order `1`（两个用途排序都排在已有来源之后）, capabilities `metadata = true, metadata_paging = true, metadata_thumbnails = true, metadata_resolution = true, lyrics = true, lyrics_download = true`, auth `Some(AuthKind::QrLogin)`
  - metadata payload：直接保存 `crate::netease::NeteaseCandidate`（需 `Clone + Send + Sync`）
  - `MetadataProvider::validate`: title 为空 → `InvalidQuery`；`ctx.auth.access_token` 为空 → `LoginRequired`
  - `MetadataProvider::search`: 调用 `netease::search_candidates(app_id, private_key, device_id, access_token, &query.title, offset, limit)`，offset = `page * page_size`；转换为统一候选并保留 `total`
  - `MetadataProvider::resolve`: payload downcast 失败 → `InvalidCandidate`；调用 `netease::resolve_candidate`
  - `MetadataProvider::thumbnail`: payload downcast 后调用 `netease::fetch_thumbnail`
  - `LyricProvider::search`: title 为空 → `InvalidQuery`；token 为空 → `LoginRequired`；keyword = title（artist 非空时 `"{title} {artist}"`）；调用 `netease::search_lyrics(app_id, private_key, device_id, access_token, &keyword, 5)`，转成统一 `LyricCandidate { source: netease, id: song_id, synced_lyrics: Some(lyrics), duration_secs: None, ... }`
  - `pub(crate) fn map_netease_error(source: &SourceId, err: NeteaseError) -> SourceError`：
    - `LoginRequired -> LoginRequired`
    - `NotAuthorized(msg) -> NotAuthorized` detail 为安全 msg
    - `InvalidConfig(msg) -> MissingConfig`
    - `InvalidResponse(msg) -> InvalidResponse`
    - `Network(msg) -> Network`
    - `NoMatch(msg) -> NoMatch`
    - `Api { code, message } -> Other`，detail 为 `format!("API error ({code}): {message}")`（message 不得包含 token/签名；沿用现有 `NeteaseError` 已有安全处理）

- [ ] **Step 1: 写失败测试**

测试：
- `descriptor` 能力/排序/auth 正确。
- metadata/lyric `validate`：空标题 → `InvalidQuery`；空 token → `LoginRequired`。
- `map_netease_error` 覆盖 `LoginRequired`、`NotAuthorized`、`Api`、`InvalidConfig`、`Network`、`NoMatch`；断言 `Api` detail 包含 `(1402)` 且不包含 token 字样。
- `resolve` 传入错误 payload 返回 `InvalidCandidate`；把 `NeteaseLyric { song_id: "42", lyrics: "[00:00]x", ... }` 转 unified 候选后 source 为 `netease`、id 为 `"42"`、`lyrics()` 返回该文本。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test sources::netease`
Expected: 编译失败或测试失败。

- [ ] **Step 3: 实现适配器并注册到 `builtin()`**

确保 `NeteaseCandidate` 的字段访问满足 payload clone（需要时给 `NeteaseCandidate` derive `Clone` 已有，补充 `Send + Sync` 检查）。

- [ ] **Step 4: 运行测试**

Run: `cargo test sources::netease && cargo test`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add src/sources src/netease.rs
git commit -m "refactor: add netease metadata and lyric provider adapter"
```

---

### Task 6: 内置注册表、Settings SourceId 与能力校验

**Files:**
- Modify: `src/settings.rs`, `src/sources/registry.rs`, `src/sources/mod.rs`, `src/main.rs`

**Interfaces:**
- Produces:
  - `SourceRegistry::builtin()` 返回包含 MusicBrainz、Netease、LRCLIB 三个条目的注册表，并测试排序/默认值/能力。
  - `Settings.lookup_source: SourceId`，默认 `SourceId::new("musicbrainz")`；`Settings.lyrics_source: SourceId`，默认 `SourceId::new("lrclib")`。
  - `Settings::normalize_sources(&mut self, registry: &SourceRegistry) -> bool`：把无效用途来源改为默认值，返回是否发生修改。
  - 移除或兼容保留旧 `LookupSource` / `LyricsSource` 枚举；如保留则仅作为旧代码过渡别名，不再用于序列化。
- 兼容性：`Settings::load_from` 能读取 `{"lookup_source":"netease","lyrics_source":"lrclib"}`；未知字符串和用途不匹配字符串加载成功，经 `normalize_sources` 修正。

- [ ] **Step 1: 写失败测试**

在 `settings.rs` 测试：
- 默认设置序列化后 `lookup_source` 为 `"musicbrainz"`、`lyrics_source` 为 `"lrclib"`。
- 旧 JSON 字符串直接反序列化成功。
- `{"lookup_source":"lrclib","lyrics_source":"musicbrainz"}` 经 `normalize_sources(&SourceRegistry::builtin())` 后回退为 `musicbrainz` / `lrclib` 且返回 `true`。
- `{"lookup_source":"unknown","lyrics_source":"unknown"}` 同样回退。

在 `registry.rs` 测试：
- `builtin().metadata_sources()` 顺序为 `[musicbrainz, netease]`；`lyric_sources()` 为 `[lrclib, netease]`；默认分别是 `musicbrainz` / `lrclib`；每个来源能力正确。
- 两个内置来源都能从注册表取出对应 provider。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test settings::tests:: source`（或 `cargo test settings::tests::` / `cargo test sources::registry`）
Expected: 编译失败或测试失败。

- [ ] **Step 3: 实现设置迁移和内置注册表**

注意此任务只改 settings/registry；`app.rs` 中临时引用旧类型的地方如果编译失败，先在本任务内用 `SourceId::new("...")` 适配或暂留小型转换 helper，完整 UI 替换在 Task 9/10 做。

- [ ] **Step 4: 运行测试**

Run: `cargo test settings::tests:: && cargo test sources::registry && cargo test`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add src/settings.rs src/sources src/main.rs
git commit -m "refactor: migrate source settings to stable source ids"
```

---

### Task 7: AuthManager 与语义认证状态

**Files:**
- Create: `src/auth/mod.rs`, `src/auth/netease.rs`
- Modify: `src/main.rs`, `src/app.rs`, `src/i18n.rs`, `src/settings.rs`

**Interfaces:**
- Produces（`auth/mod.rs`）：
  - `pub enum AuthStatus { NotRequired, MissingConfig, NeedsLogin, Ready, Failed { kind: SourceErrorKind } }`
  - `pub enum QrStatus { Starting, Waiting, Scanned, Expired, Failed(SourceError) }`（语义状态，不携带预格式化字符串）
  - `pub struct QrLoginUi { pub url: Option<String>, pub status: QrStatus }`
  - `pub struct AuthManager { netease: NeteaseAuthState, qr_login: Option<QrLoginUi>, qr_seq: u64 }`，实现：
    - `load()`（测试 `default()`）
    - `status(&self, source: &SourceId, settings: &Settings) -> AuthStatus`
    - `snapshot(&self, source: &SourceId, settings: &Settings) -> AuthSnapshot`
    - `login_ui(&self) -> Option<&QrLoginUi>`
    - `qr_seq(&self) -> u64`
    - `set_qr_login(&mut self, ui: Option<QrLoginUi>)`
    - `bump_qr_seq(&mut self) -> u64`
    - `apply_qr_poll(&mut self, seq: u64, result: &Result<QrPoll, NeteaseError>, source: &SourceId, settings: &Settings) -> bool`：seq 过期返回 false；处理 Waiting/Scanned/Expired/Confirmed/Error；Confirmed 保存 tokens/持久化/清空 qr；Error 转 `QrStatus::Failed(SourceError)`；保持现有会话字段和 `netease-session.json` 逻辑（生产写文件，测试不写）。
    - `clear_user_token(&mut self, source: &SourceId)`、`logout(&mut self, source: &SourceId)`、`ensure_device_id(&mut self)`、`is_valid_for_source(...)`
  - `NeteaseAuthState` 包装现有 `NeteaseSession` + 凭据解析逻辑。
- `app.rs` 用 `auth: AuthManager` 替换 `netease_session/qr_login/qr_seq` 字段；保留现有方法名 `start_qr_login`、`close_qr_login`、`apply_qr_poll`、`logout_netease` 作为转发/编排层，使现有测试继续工作；`texts` 新增/调整按 `AuthStatus`/`QrStatus` 生成文案的方法。
- 设计约束：后台扫码/轮询仍由 `app.rs` 的 `cx.spawn_in` 启动，但状态修改统一调用 `AuthManager` 方法；认证状态文案在渲染时由 `Texts` 生成，不在状态中保存格式化文本。

- [ ] **Step 1: 写失败测试**

在 `auth/mod.rs` 测试：
- 未配置凭证时 `status` 为 `MissingConfig`；有凭证未登录为 `NeedsLogin`；有效用户会话为 `Ready`；无 auth 的来源为 `NotRequired`。
- `apply_qr_poll` 的 Waiting/Scanned/Confirmed/Expired/LoginRequired 状态转换；过期 seq 不修改状态；Confirmed 后 `status == Ready` 且 session 字段正确。
- `snapshot` 对未配置/未登录/已登录返回正确 `configured`、`access_token`、`user_session`。

在 `app.rs` 现有 QR 测试中保持方法调用或调整为新的 `AuthManager` 接口，确保以下仍通过：
- `qr_poll_updates_session_and_login_state_machine_test`
- `blocked_qr_login_states_never_start_network_tasks_test`
- `qr_overlay_renders_qr_code_and_retry_test`
- 网易云元数据/歌词查询未配置凭证、未登录测试。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test auth::` 和现有 QR 测试
Expected: 编译失败或测试失败。

- [ ] **Step 3: 实现 `src/auth/` 并迁移 app 状态**

把现有 `QrStatus` / `QrLoginUi` / `apply_qr_poll` / session 读写/令牌处理迁入 `auth`，`app.rs` 删除对应字段与逻辑，只保留 UI 文案生成和异步 spawn。`main.rs` 增加 `mod auth;`。

- [ ] **Step 4: 运行全部测试**

Run: `cargo test`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add src/auth src/app.rs src/i18n.rs src/main.rs src/settings.rs
git commit -m "refactor: centralize auth state in auth manager"
```

---

### Task 8: 通用来源栏、通用认证控件与设置接入

**Files:**
- Modify: `src/app.rs`, `src/i18n.rs`, `src/settings.rs`

**Interfaces:**
- Produces：
  - `Texts` 方法签名：
    - `source_name(&self, source: &SourceId) -> String`（musicbrainz → "MusicBrainz"；netease → "NetEase"/"网易云"；lrclib → "LRCLIB"；未知使用 ID）
    - `source_metadata_title(&self, source: &SourceId) -> String` / `source_metadata_hint(&self, source: &SourceId) -> String`
    - `source_lyrics_title(&self, source: &SourceId) -> String` / `source_lyrics_hint(&self, source: &SourceId) -> String`
    - `auth_status_label(&self, source: &SourceId, status: &AuthStatus) -> String`
    - `qr_status_label(&self, status: &QrStatus) -> String`
    - `source_error(&self, error: &SourceError) -> String`
  - 通用渲染函数（均返回 `Div` 且 `#[inline(never)]`）：
    - `render_source_bar(&self, kind: SourceBarKind, source: &SourceId, pending: bool, cx) -> Div`
      - `SourceBarKind::{Metadata, Lyrics}`；从 `SourceRegistry` 取排序后的 descriptor 生成来源按钮，按钮 ID `lookup-source-{id}` / `lyrics-source-{id}`；标题按 descriptor/i18n 显示、描述完整换行；包含搜索按钮 `lookup-search` / `lyrics-search`；若 descriptor.auth 存在，显示通用账号状态和登录按钮（歌曲栏 ID `netease-login`，歌词栏 ID `lyrics-netease-login`）。
    - `render_auth_controls(&self, source: &SourceId, id_prefix: &'static str, cx) -> Div`
    - `source_button(...)` / `set_metadata_source` / `set_lyric_source` 调 `SourceId` 更新设置并持久化。
- `Settings` 迁移完成后，`app.rs` 不再使用 `LookupSource` / `LyricsSource` 枚举；`settings.lookup_source` / `lyrics_source` 为 `SourceId`，启动/加载时调用 `normalize_sources(&registry)` 并保存修正值。
- `render_lyrics_bar` / `render_lookup_bar` 改为调用通用 `render_source_bar`；保留 `#[inline(never)]` 拆分防止栈溢出。

- [ ] **Step 1: 写失败测试**

扩展/新增 UI 测试：
- 打开编辑器后渲染帧，`lookup-source-musicbrainz`、`lookup-source-netease`、`lyrics-source-lrclib`、`lyrics-source-netease` 均可见；点击歌词来源按钮切换设置、持久化（测试构建不写磁盘但设置内存值改变）；默认歌词来源为 `lrclib`。
- 歌曲查询栏和歌词查询栏都选择网易云时同时渲染（`window.render_frame` 不 panic），`netease-login` 与 `lyrics-netease-login` 均可见。
- i18n 测试：`source_name`、来源标题/描述、未知来源回退文案；`auth_status_label` 在英/简/繁下生成不同语言文本。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test app::tests::lyrics_search_requires_file_and_title_test app::tests::settings_source_switch_and_netease_account_controls_test`
Expected: 编译失败或断言失败。

- [ ] **Step 3: 实现通用来源栏和认证控件**

将原 `render_lookup_bar` / `render_lyrics_bar` 的来源按钮、标题、提示、账号逻辑抽成通用函数；保留 `lyrics_bar`/`lookup_bar` 两个调用点以保持渲染函数栈帧小。设置持久化调用 `persist_settings`。

- [ ] **Step 4: 运行测试**

Run: `cargo test`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add src/app.rs src/i18n.rs src/settings.rs
git commit -m "refactor: render metadata and lyric source bars from registry"
```

---

### Task 9: 通用歌曲信息查询流程

**Files:**
- Modify: `src/app.rs`

**Interfaces:**
- 删除 `CandidateItem`、`CandidateQuery` 中的来源专用分支（可替换为 `CandidateQuery { source: SourceId, title: String, artist: String }`）、`FetchedPage` 枚举。
- `CandidateList.items: Vec<MetadataCandidate>`；缩略图逻辑按 `candidate.source` 调用 `registry.metadata(&candidate.source).thumbnail(...)`。
- `start_lookup` 统一流程：
  1. 从表单读 title/artist/album，来源 `self.settings.lookup_source`；
  2. 检查当前来源支持 metadata（否则状态显示通用错误）；
  3. `AuthManager` 前置校验/准备认证：缺失配置 → 错误不联网；需要登录 → 打开 QR；
  4. 构造 `ProviderContext`（通过 `auth.snapshot`），后台调用 `provider.validate` + `provider.search(&ctx, &MetadataQuery, &PageRequest)`;
  5. 结果返回后统一更新候选弹窗；错误通过 `source_error` 显示；`LoginRequired` 走 `AuthManager` 清 token + 打开 QR；`NotAuthorized` 仅显示错误；
  6. 分页 `go_to_candidates_page` 调用同一 provider `search` 对应 page；
  7. `select_candidate` 调用同一 provider `resolve`，缩略图调用 `thumbnail`；不再有 `CandidateItem::MusicBrainz/Netease` 分支。
- 保留 `Texts::candidate_resolving`/`no_matches`/`filled*` 文案逻辑；候选项 OpenCC 转换仍作用于 `outcome` 文本字段。

- [ ] **Step 1: 写失败测试**

在 `app.rs` 测试中：
- 构造 fake `MetadataProvider` 注册到测试用 registry（或使用内置注册表并注入 fake 来源），验证搜索显示候选项、翻页请求 offset/limit、选择候选项解析后填充字段。
- 验证来源返回 `LoginRequired` 时清 token/打开 QR/丢弃结果；返回 `NotAuthorized` 时保留 session 且只显示错误（可通过 fake provider 测试）。
- 现有 `candidate_popup_*`、`netease_candidate_picker_*`、`lookup_requires_title_and_artist_test`、`opening_another_file_discards_pending_lookup_test` 全部保持通过（按新通用流程更新必要的注入 helper）。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test app::tests::candidate_ app::tests::netease_candidate_picker`
Expected: 编译失败或测试失败。

- [ ] **Step 3: 实现统一元数据查询流程**

把 `start_lookup`/`start_netease_lookup` 合并为 `start_lookup` 通用实现；`select_candidate`/`go_to_candidates_page` 通过 registry 调用；删除旧 `show_musicbrainz_candidates`/`show_netease_candidates` 的来源专用分支或改成测试用通用构造 helper。

- [ ] **Step 4: 运行全部测试**

Run: `cargo test`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add src/app.rs
git commit -m "refactor: unify metadata lookup flow through providers"
```

---

### Task 10: 通用歌词查询流程

**Files:**
- Modify: `src/app.rs`

**Interfaces:**
- `start_lyric_search` 统一流程：
  1. 当前来源 `self.settings.lyrics_source`，读取 Title/Artist/Album；
  2. 确认来源支持 lyrics；
  3. 网易云等 auth 来源通过 `AuthManager` 前置校验/准备认证；
  4. 后台 `provider.validate` + `LyricProvider::search(&ProviderContext, &LyricQuery)`；
  5. 结果存入 `LyricsPopup { candidates: Vec<LyricCandidate>, matches, preview, source: SourceId }`，排序、匹配高亮、预览、下载逻辑保持；
  6. 若来源返回 `LoginRequired`，统一清 token/打开 QR；`NotAuthorized` 只显示错误；不存在任何自动回退到其他歌词来源的逻辑。
- 删除 `netease_lyric_candidates`、`LyricSource` 别名/转换代码；`LyricSource::Lrclib/Netease` 改用 `SourceId`。
- 保留 `download_lyric_candidate` 的 `save_lrc` 行为、源徽标、预览滚动条、匹配标签与唯一 a11y ID。

- [ ] **Step 1: 写失败测试**

在 `app.rs` 测试：
- 使用 fake `LyricProvider` 验证搜索、来源徽标、匹配排序/标签、预览、下载同名 `.lrc`。
- 验证歌词来源为 LRCLIB 失败时不会调用/打开网易云（fake provider 计数或状态断言）。
- 验证歌词来源缺少配置/未登录/`LoginRequired` 的错误编排与现有网易云歌词测试一致。
- 现有 `lyrics_popup_previews_and_downloads_same_named_lrc_test`、`lyric_candidates_rank_album_and_duration_matches_test`、`netease_lyric_fallback_popup_shows_source_and_downloads_cleaned_lrc_test`、`netease_lyrics_require_credentials_and_qr_login_test` 保持通过（按当前测试名称可改为 source-generic 名称）。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test app::tests::lyric`
Expected: 编译失败或测试失败。

- [ ] **Step 3: 实现统一歌词流程**

`start_lyric_search` 通过 registry 调 provider；更新 `show_lyric_results_from` 使 `source: SourceId`；渲染弹窗源徽标使用 `Texts::source_name(&source)`；保留回退文案无来源自动回退。

- [ ] **Step 4: 运行全部测试**

Run: `cargo test`
Expected: 通过。

- [ ] **Step 5: 提交**

```bash
git add src/app.rs
git commit -m "refactor: unify lyric lookup flow through providers"
```

---

### Task 11: 清理旧分支、补充接入文档与最终验证

**Files:**
- Create: `docs/adding-a-source.md`
- Modify: `src/app.rs`, `src/settings.rs`, `src/i18n.rs`, `src/sources/mod.rs`

**Interfaces:**
- 删除不再使用的旧来源枚举/转换 helper/重复错误文案（确保 `cargo build` 无 dead_code 警告）。
- `docs/adding-a-source.md` 说明：
  1. 新建 `src/sources/<id>.rs` 实现 `MetadataProvider` / `LyricProvider`（按需要）
  2. 定义 `SourceDescriptor`（id/icon/order/能力/auth）
  3. 在 `SourceRegistry::builtin()` 注册
  4. 在 `Texts` 增加来源名称和标题/提示文案（或依赖通用回退）
  5. 映射 `SourceErrorKind` 并编写 mock server 与 UI 测试
  6. 如需要认证，增加 `AuthManager` 驱动并测试登录流

- [ ] **Step 1: 搜索并清理旧分支**

Run: `grep -R "CandidateItem\|FetchedPage\|netease_lyric_candidates\|LookupSource\|LyricsSource\|LyricSource" src`
Expected: 仅剩确认可删除的兼容代码或测试名；删除旧逻辑并重命名测试中明显过时的 helper。

- [ ] **Step 2: 编写 `docs/adding-a-source.md`**

按上述 6 点写简洁接入说明和最小测试样例。

- [ ] **Step 3: 全量验证**

Run:
```bash
cargo test
cargo build
cargo run -- --demo
```
Expected: `cargo test` 全部通过（除 marked ignored 的网络测试）；`cargo build` 无警告；`cargo run -- --demo` 窗口正常启动且无栈溢出/重复 a11y 节点 panic。

- [ ] **Step 4: 提交**

```bash
git add docs/adding-a-source.md src
git commit -m "docs: document adding a query source and finish provider cleanup"
```
